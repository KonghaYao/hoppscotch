import { afterEach, describe, expect, test, vi } from "vitest";
import { TerminalInput, type InputEvent } from "../../terminal/input";

function capture() {
  const events: InputEvent[] = [];
  const parser = new TerminalInput((event) => events.push(event));
  return { parser, events };
}

describe("terminal input", () => {
  afterEach(() => {
    vi.useRealTimers();
  });

  test("decodes mouse presses, drags and releases at every byte split", () => {
    const report = Buffer.from("\x1b[<0;1;9M\x1b[<32;125;10M\x1b[<0;125;10m");
    for (let i = 0; i <= report.length; i++) {
      const { parser, events } = capture();
      parser.feed(report.subarray(0, i));
      parser.feed(report.subarray(i));
      const base = { type: "mouse", button: 0, delta: 0 };
      expect(events).toEqual([
        { ...base, action: "down", x: 0, y: 8 },
        { ...base, action: "move", x: 124, y: 9 },
        { ...base, action: "up", x: 124, y: 9 },
      ]);
      parser.dispose();
    }
  });

  test("keeps right clicks, hover and scroll distinct from left clicks", () => {
    const { parser, events } = capture();
    parser.feed("\x1b[<18;4;8M\x1b[<35;4;8M\x1b[<64;4;8M\x1b[<65;4;8M");
    const base = { type: "mouse", x: 3, y: 7 };
    expect(events).toEqual([
      { ...base, action: "down", button: 2, delta: 0 },
      { ...base, action: "move", button: 3, delta: 0 },
      { ...base, action: "wheel", button: 0, delta: -1 },
      { ...base, action: "wheel", button: 1, delta: 1 },
    ]);
  });

  test("keeps UTF-8 intact and emits exactly one inert paste event", () => {
    const { parser, events } = capture();
    const data = "数\x1b[200~中🌐\r\n\tq\x03\x1b[<0;1;1M\x1b[201~\r";
    for (const byte of Buffer.from(data)) parser.feed(Buffer.from([byte]));
    expect(events).toEqual([
      { type: "text", text: "数", paste: false },
      { type: "text", text: "中🌐\n\tq[<0;1;1M", paste: true },
      { type: "key", key: "enter" },
    ]);
  });

  test("ignores invalid reports, unsupported CSI, OSC and split ST", () => {
    const { parser, events } = capture();
    parser.feed("\x1b[<0;0;1M\x1b[<128;1;1M\x1b[<66;1;1M\x1b[?1006h");
    parser.feed("\x1b[1;2;3q\x1b]0;quit\x03\r\x1b[<0;1;1M\x1b");
    parser.feed("\\\x1b]52;untrusted\x07hello");
    expect(events).toEqual([{ type: "text", text: "hello", paste: false }]);
  });

  test("decodes editing and navigation keys without leaking raw bytes", () => {
    const { parser, events } = capture();
    parser.feed("\r\n\t\x1b[Z\x7f\x1b[3~\x1b[A\x1bOB\x1b[1;5D");
    parser.feed("\x1b[H\x1b[F\x1b[5~\x1b[6~\x03\x15");
    expect(events).toEqual([
      { type: "key", key: "enter" },
      { type: "key", key: "tab" },
      { type: "key", key: "tab", shift: true },
      { type: "key", key: "backspace" },
      { type: "key", key: "delete" },
      { type: "key", key: "up" },
      { type: "key", key: "down" },
      { type: "key", key: "left", ctrl: true },
      { type: "key", key: "home" },
      { type: "key", key: "end" },
      { type: "key", key: "pageup" },
      { type: "key", key: "pagedown" },
      { type: "key", key: "c", ctrl: true },
      { type: "key", key: "u", ctrl: true },
    ]);
  });

  test("waits only for a bare ESC, keeping partial reports and paste inert", () => {
    vi.useFakeTimers();
    const { parser, events } = capture();
    parser.feed("\x1b");
    vi.advanceTimersByTime(15);
    parser.feed("[<0;1;");
    vi.advanceTimersByTime(500);
    expect(events).toEqual([]);
    parser.feed("2M\x1b");
    vi.advanceTimersByTime(100);
    parser.feed("\x1b[200~\x1b");
    vi.advanceTimersByTime(500);
    expect(events).toEqual([
      { type: "mouse", action: "down", x: 0, y: 1, button: 0, delta: 0 },
      { type: "key", key: "escape" },
    ]);
    parser.dispose();
  });

  test("stops callbacks on disposal, including mid-read", () => {
    vi.useFakeTimers();
    const { parser, events } = capture();
    parser.feed("\x1b");
    parser.dispose();
    vi.runAllTimers();
    parser.feed("ignored");
    expect(events).toEqual([]);
    const stop = new TerminalInput((event) => {
      events.push(event);
      stop.dispose();
    });
    stop.feed("\x03\x1b[<0;1;1M");
    expect(events).toEqual([{ type: "key", key: "c", ctrl: true }]);
  });
});
