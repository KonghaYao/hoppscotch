import type { Canvas } from "../terminal/canvas";
import { TerminalInput } from "../terminal/input";
import { Workbench } from "../terminal/workbench";

const enter =
  "\x1b[?1049h\x1b[?25l\x1b[?2004h\x1b[?1002h\x1b[?1003h\x1b[?1006h";
const leave =
  "\x1b[?1006l\x1b[?1003l\x1b[?1002l\x1b[?2004l\x1b[0m\x1b[?25h\x1b[?1049l";

export async function tui(initialUrl = ""): Promise<void> {
  const { stdin, stdout } = process;
  if (!stdin.isTTY || !stdout.isTTY) {
    console.error(
      "hopp tui requires an interactive terminal. Use hopp test for CI."
    );
    process.exitCode = 1;
    return;
  }
  const wasRaw = stdin.isRaw;
  await new Promise<void>((resolve, reject) => {
    let previous: Canvas | undefined;
    let closed = false;
    let tick: NodeJS.Immediate | undefined;
    const app = new Workbench(
      initialUrl,
      schedule,
      () => close(),
      (text) => {
        // Only an explicit Copy action may request OSC 52. The payload is
        // plain text encoded as base64, never a response-derived escape.
        stdout.write(
          "\x1b]52;c;" + Buffer.from(text).toString("base64") + "\x07"
        );
      }
    );
    const input = new TerminalInput((e) => {
      if (e.type === "key" && e.ctrl && e.key === "c") return close(130);
      try {
        if (app.input(e) && !closed) paint();
      } catch (err) {
        close(1, err);
      }
    });
    const data = (buf: Buffer) => input.feed(buf);
    const end = () => close();
    const interrupt = () => close(130);
    const terminate = () => close(143);
    const hangup = () => close(129);
    function paint() {
      if (closed) return;
      try {
        const next = app.render(stdout.columns || 80, stdout.rows || 24);
        const out = next.render(previous);
        if (out) stdout.write(out);
        previous = next;
      } catch (err) {
        close(1, err);
      }
    }
    function schedule() {
      if (!closed && !tick)
        tick = setImmediate(() => {
          tick = undefined;
          paint();
        });
    }
    function close(code = 0, err?: unknown) {
      if (closed) return;
      closed = true;
      if (tick) clearImmediate(tick);
      input.dispose();
      app.dispose();
      stdin.off("data", data);
      stdin.off("end", end);
      stdout.off("resize", paint);
      process.off("SIGINT", interrupt);
      process.off("SIGTERM", terminate);
      process.off("SIGHUP", hangup);
      stdin.pause();
      try {
        stdin.setRawMode(wasRaw);
      } finally {
        stdout.write(leave);
      }
      if (code) process.exitCode = code;
      if (err) reject(err);
      else resolve();
    }
    try {
      stdin.setRawMode(true);
      stdout.write(enter);
      process.once("SIGINT", interrupt);
      process.once("SIGTERM", terminate);
      process.once("SIGHUP", hangup);
      stdout.on("resize", paint);
      stdin.once("end", end);
      stdin.on("data", data);
      stdin.resume();
      paint();
    } catch (err) {
      close(1, err);
    }
  });
}
