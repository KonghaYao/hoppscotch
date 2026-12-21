import { spawnSync } from "node:child_process";
import { statSync } from "node:fs";
import { resolve } from "node:path";
import { emitKeypressEvents, type Key } from "node:readline";

const methods = ["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS"];
const previewLimit = 128 * 1024;
const labels = {
  url: "URL",
  headers: "Headers (JSON object)",
  body: "Body",
  collection: "Collection file",
  env: "Environment file (optional)",
};
type Field = keyof typeof labels;

// Never replay terminal control sequences from HTTP data or pasted text.
function clean(text: string) {
  return text.replace(
    /[\u0000-\u001f\u007f-\u009f\u202a-\u202e\u2066-\u2069]/g,
    ""
  );
}

function wrap(text: string, width: number) {
  const rows: string[] = [];
  for (const line of text.split(/\r?\n/)) {
    let row = "";
    let cells = 0;
    for (const char of clean(line.replace(/\t/g, "  "))) {
      const size =
        /[\p{Script=Han}\p{Script=Hangul}\p{Script=Katakana}\p{Script=Hiragana}\p{Extended_Pictographic}\uff01-\uff60]/u.test(
          char
        )
          ? 2
          : 1;
      if (cells + size > width) {
        rows.push(row);
        cells = 0;
        row = "";
      }
      row += char;
      cells += size;
    }
    rows.push(row);
  }
  return rows;
}

function requestHeaders(input: string) {
  const data = JSON.parse(input.trim() || "{}");
  if (!data || typeof data !== "object" || Array.isArray(data)) {
    throw new Error(
      'Enter headers as JSON, e.g. {"Accept":"application/json"}'
    );
  }
  const headers = new Headers();
  for (const [key, value] of Object.entries(data)) {
    if (typeof value !== "string")
      throw new Error("Header values must be strings");
    headers.set(key, value);
  }
  return headers;
}

async function preview(response: Response) {
  const reader = response.body?.getReader();
  if (!reader) return "(empty body)";
  const decoder = new TextDecoder();
  let remaining = previewLimit;
  let text = "";
  for (;;) {
    const { done, value } = await reader.read();
    if (done) return text + decoder.decode() || "(empty body)";
    text += decoder.decode(value.subarray(0, remaining), { stream: true });
    remaining -= value.length;
    if (remaining < 0) {
      await reader.cancel();
      return text + "\n[Preview truncated at 128 KiB]";
    }
  }
}

function localFile(path: string) {
  const file = resolve(path);
  if (!statSync(file).isFile()) throw new Error("Choose a local file");
  return file;
}

export async function tui(initialUrl = ""): Promise<void> {
  const { stdin, stdout } = process;
  if (!stdin.isTTY || !stdout.isTTY) {
    console.error(
      "hopp tui requires an interactive terminal. Use hopp test for CI."
    );
    process.exitCode = 1;
    return;
  }

  const fields = {
    url: initialUrl,
    headers: "",
    body: "",
    collection: "",
    env: "",
  };
  let method = 0;
  let editing: Field | undefined = initialUrl ? undefined : "url";
  let draft = "";
  let position = 0;
  let status = "Ready";
  let response = "";
  let wrapped: { text: string; width: number; rows: string[] } | undefined;
  let offset = 0;
  let pageSize = 1;
  let active: AbortController | undefined;
  let returning = false;
  let closed = false;
  const wasRaw = stdin.isRaw;
  const color = (s: string, n: number) => `\x1b[${n}m${s}\x1b[0m`;
  const error = (e: unknown) => (e instanceof Error ? e.message : String(e));

  function screen(on: boolean) {
    stdin.setRawMode(on || wasRaw);
    stdout.write(
      on
        ? "\x1b[?1049h\x1b[?25l\x1b[?2004h"
        : "\x1b[0m\x1b[?2004l\x1b[?25h\x1b[?1049l"
    );
  }

  function draw() {
    if (closed || returning) return;
    const width = Math.max(2, (stdout.columns || 80) - 1);
    const height = stdout.rows || 24;
    const clip = (text: string) => wrap(text, width)[0];
    if (height < 9 || width < 29) {
      stdout.write("\x1b[H\x1b[2J" + clip("Resize terminal to 30 × 9"));
      return;
    }
    if (!wrapped || wrapped.width !== width || wrapped.text !== response) {
      wrapped = { text: response, width, rows: wrap(response, width) };
    }
    const rows = wrapped.rows;
    pageSize = height - 7;
    offset = Math.max(0, Math.min(offset, rows.length - pageSize));
    const info = fields.headers.trim() ? "set" : "none";
    const message = active ? "Sending…   Esc cancel" : status;
    const lines = [
      color(clip("Hoppscotch  /  HTTP workspace"), 96),
      clip(`[m] ${methods[method]}   [u] ${fields.url || "Enter URL"}`),
      clip(
        `[h] Headers ${info}   [b] Body ${Buffer.byteLength(fields.body)} B   [c] Collection`
      ),
      color(clip(message), 93),
      ...rows.slice(offset, offset + pageSize),
    ];
    while (lines.length < height - 3) lines.push("");
    lines.push(
      color(
        clip(
          `↑↓ PgUp PgDn   ${offset + 1}–${Math.min(rows.length, offset + pageSize)} / ${rows.length}`
        ),
        90
      )
    );
    if (editing) {
      const chars = Array.from(draft);
      const left = wrap(
        chars.slice(0, position).join(""),
        Math.floor(width / 2)
      ).pop()!;
      const right = wrap(
        chars.slice(position).join(""),
        Math.floor(width / 2) - 1
      )[0];
      lines.push(
        color(
          clip(
            `${labels[editing]}   Enter confirm   Esc cancel   Ctrl+U clear`
          ),
          96
        )
      );
      lines.push(left + color("▏", 96) + right);
    } else {
      lines.push(clip("Enter/s Send   x Clear   q Quit"));
      lines.push(
        clip("u URL   m Method   h Headers   b Body   c Run collection")
      );
    }
    stdout.write("\x1b[H" + lines.map((line) => line + "\x1b[K").join("\r\n"));
  }

  function cancel() {
    active?.abort();
    active = undefined;
    status = "Cancelled";
  }

  async function send() {
    const controller = new AbortController();
    active = controller;
    offset = 0;
    response = "";
    draw();
    const start = performance.now();
    try {
      const url = new URL(fields.url);
      if (!["http:", "https:"].includes(url.protocol))
        throw new Error("Use HTTP or HTTPS");
      const verb = methods[method];
      const result = await fetch(url, {
        method: verb,
        headers: requestHeaders(fields.headers),
        body:
          verb === "GET" || verb === "HEAD"
            ? undefined
            : fields.body || undefined,
        signal: AbortSignal.any([
          controller.signal,
          AbortSignal.timeout(30000),
        ]),
        redirect: "manual",
      });
      const text = await preview(result);
      if (active !== controller) return;
      const headers: string[] = [];
      result.headers.forEach((value, key) => headers.push(`${key}: ${value}`));
      status = `HTTP ${result.status} ${result.statusText}   ${Math.round(performance.now() - start)} ms`;
      response = [text, "", "Response headers", ...headers].join("\n");
    } catch (e) {
      if (active === controller) status = error(e);
    } finally {
      if (active === controller) {
        active = undefined;
        draw();
      }
    }
  }

  function edit(field: Field) {
    editing = field;
    draft = fields[field];
    position = Array.from(draft).length;
  }

  function confirm(field: Field) {
    if (field === "headers") requestHeaders(draft);
    if (field === "collection" || (field === "env" && draft)) localFile(draft);
    fields[field] = draft;
    editing = undefined;
    status = "Ready";
    if (field === "collection") return edit("env");
    if (field !== "env") return;

    // Use the exact same runner, sandbox and exit status as "hopp test".
    const args = [
      "--no-node-snapshot",
      process.argv[1],
      "test",
      localFile(fields.collection),
    ];
    if (fields.env) args.push("--env", localFile(fields.env));
    screen(false);
    stdin.pause();
    const child = spawnSync(process.execPath, args, { stdio: "inherit" });
    status =
      child.error?.message ||
      `Collection finished (${child.signal || child.status})`;
    returning = true;
    stdout.write("\n" + clean(status) + "   Press any key to return\n");
    stdin.setRawMode(true);
    stdin.resume();
  }

  await new Promise<void>((done) => {
    function close(code = 0) {
      if (closed) return;
      closed = true;
      cancel();
      stdin.off("keypress", keypress);
      stdin.off("end", end);
      stdout.off("resize", draw);
      process.off("SIGINT", interrupt);
      process.off("SIGTERM", terminate);
      stdin.pause();
      if (!returning) screen(false);
      else stdin.setRawMode(wasRaw);
      if (code) process.exitCode = code;
      done();
    }
    const end = () => close();
    const interrupt = () => close(130);
    const terminate = () => close(143);
    let pasting = false;
    let pasted = "";
    function keypress(text: string | undefined, key: Key) {
      if (key.name === "paste-start") {
        pasting = true;
        pasted = "";
        return;
      }
      if (key.name === "paste-end") {
        pasting = false;
        if (editing) {
          const chars = Array.from(draft);
          draft =
            chars.slice(0, position).join("") +
            pasted +
            chars.slice(position).join("");
          position += Array.from(pasted).length;
        }
        pasted = "";
        return draw();
      }
      if (pasting) {
        if (editing && text) pasted += clean(text);
        return;
      }
      if (key.ctrl && key.name === "c") return interrupt();
      if (returning) {
        returning = false;
        screen(true);
        return draw();
      }
      try {
        if (editing) {
          const chars = Array.from(draft);
          if (text && !key.ctrl && !key.meta && clean(text) === text) {
            const input = Array.from(text);
            chars.splice(position, 0, ...input);
            position += input.length;
          } else if (key.name === "escape") editing = undefined;
          else if (key.name === "return" || key.name === "enter") {
            confirm(editing);
            return draw();
          } else if (key.ctrl && key.name === "u") {
            draft = "";
            position = 0;
            return draw();
          } else if (key.name === "backspace" && position)
            chars.splice(--position, 1);
          else if (key.name === "delete") chars.splice(position, 1);
          else if (key.name === "left" && position) position--;
          else if (key.name === "right" && position < chars.length) position++;
          else if (key.name === "home") position = 0;
          else if (key.name === "end") position = chars.length;
          if (editing) draft = chars.join("");
        } else if (text === "q") return close();
        else if (active) {
          if (key.name === "escape") cancel();
        } else if (key.name === "return" || text === "s") void send();
        else if (text === "u") edit("url");
        else if (text === "h") edit("headers");
        else if (text === "b") edit("body");
        else if (text === "m") method = (method + 1) % methods.length;
        else if (text === "c") edit("collection");
        else if (text === "x") {
          response = "";
          status = "Ready";
        } else if (key.name === "up") offset--;
        else if (key.name === "down") offset++;
        else if (key.name === "pageup") offset -= pageSize;
        else if (key.name === "pagedown") offset += pageSize;
      } catch (e) {
        status = error(e);
      }
      draw();
    }
    emitKeypressEvents(stdin);
    stdin.on("keypress", keypress);
    stdin.once("end", end);
    stdout.on("resize", draw);
    process.once("SIGINT", interrupt);
    process.once("SIGTERM", terminate);
    screen(true);
    stdin.resume();
    draw();
  });
}
