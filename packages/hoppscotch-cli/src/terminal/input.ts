import { StringDecoder } from "node:string_decoder";

export type InputEvent =
  | {
      type: "mouse";
      action: "down" | "up" | "move" | "wheel";
      x: number;
      y: number;
      button: number;
      delta: number;
    }
  | { type: "key"; key: string; ctrl?: boolean; shift?: boolean }
  | { type: "text"; text: string; paste: boolean };

const keys: Record<string, string> = {
  A: "up",
  B: "down",
  C: "right",
  D: "left",
  H: "home",
  F: "end",
  Z: "tab",
  "1~": "home",
  "3~": "delete",
  "4~": "end",
  "5~": "pageup",
  "6~": "pagedown",
  "7~": "home",
  "8~": "end",
};

function mouse(seq: string): InputEvent | undefined {
  const match = /^<(\d{1,3});(\d{1,7});(\d{1,7})([Mm])$/.exec(seq);
  if (!match) return;
  const code = Number(match[1]);
  const x = Number(match[2]) - 1;
  const y = Number(match[3]) - 1;
  if (x < 0 || y < 0 || code >= 128) return;
  const button = code & 3;
  const release = match[4] === "m";
  const motion = Boolean(code & 32);
  const base = { type: "mouse", button, x, y } as const;
  if (code & 64) {
    if (release || motion || button > 1) return;
    return { ...base, action: "wheel", delta: button ? 1 : -1 };
  }
  if (release) return { ...base, action: "up", delta: 0 };
  if (motion) return { ...base, action: "move", delta: 0 };
  if (button !== 3) return { ...base, action: "down", delta: 0 };
}

function specialKey(seq: string): InputEvent | undefined {
  // xterm sends e.g. CSI 1;5D for Ctrl+Left and CSI Z for Shift+Tab.
  const match = /^(\d+);([2-8])([A-DFHZ~])$/.exec(seq);
  const mods = match ? Number(match[2]) - 1 : 0;
  if (match) seq = (match[3] === "~" ? match[1] : "") + match[3];
  const key = keys[seq];
  if (!key) return;
  return {
    type: "key",
    key,
    ...(mods & 4 && { ctrl: true }),
    ...((mods & 1 || seq === "Z") && { shift: true }),
  };
}

type Mode = "text" | "escape" | "csi" | "ss3" | "control" | "paste";
const pasteEnd = "\x1b[201~";

/** Decode raw terminal data independently of the OS read boundaries. */
export class TerminalInput {
  private readonly decoder = new StringDecoder("utf8");
  private readonly emit: (event: InputEvent) => void;
  private mode: Mode = "text";
  private sequence = "";
  private paste = "";
  private tail = "";
  private controlEsc = false;
  private previousCR = false;
  private timer?: ReturnType<typeof setTimeout>;
  private closed = false;

  constructor(emit: (event: InputEvent) => void) {
    this.emit = emit;
  }

  dispose() {
    this.closed = true;
    clearTimeout(this.timer);
    this.paste = this.tail = "";
  }

  feed(chunk: Buffer | string) {
    if (this.closed) return;
    const decoded =
      typeof chunk === "string" ? chunk : this.decoder.write(chunk);
    if (!decoded) return;
    clearTimeout(this.timer);
    const data = this.tail + decoded;
    this.tail = "";
    let i = 0;
    while (i < data.length && !this.closed) {
      if (this.mode === "paste") {
        // Keep only enough look-behind to match a split end marker. Never
        // interpret mouse reports, Enter or Ctrl+C inside a paste as input.
        const end = data.indexOf(pasteEnd, i);
        if (end < 0) {
          const cut = Math.max(i, data.length - pasteEnd.length + 1);
          this.paste += data.slice(i, cut);
          this.tail = data.slice(cut);
          return;
        }
        const text = (this.paste + data.slice(i, end))
          .replace(/\r\n?/g, "\n")
          .replace(/[\x00-\x08\x0b-\x1f\x7f-\x9f]/g, "");
        this.paste = "";
        this.mode = "text";
        i = end + pasteEnd.length;
        this.emit({ type: "text", text, paste: true });
        continue;
      }

      const ch = data[i++];
      if (this.mode === "control") {
        // Skip OSC/DCS/APC content through BEL or ST, including split ST.
        if (ch === "\x07" || ch === "\x9c" || (this.controlEsc && ch === "\\"))
          this.mode = "text";
        this.controlEsc = ch === "\x1b";
        continue;
      }
      const crlf = this.previousCR && ch === "\n";
      this.previousCR = ch === "\r";
      if (crlf) continue;
      if (ch === "\x1b") {
        // A mouse report can follow a bare Escape before its timer fires.
        if (this.mode === "escape") this.emit({ type: "key", key: "escape" });
        this.mode = "escape";
        this.sequence = "";
      } else if (this.mode === "escape") {
        if (ch === "[") this.mode = "csi";
        else if (ch === "O") this.mode = "ss3";
        else if ("]PX^_".includes(ch)) {
          this.mode = "control";
          this.controlEsc = false;
        } else this.mode = "text";
      } else if (this.mode === "csi" || this.mode === "ss3") {
        // Consume even unsupported control sequences through their final byte.
        if (/[@-~]/.test(ch)) {
          const csi = this.mode === "csi";
          const seq = this.sequence + ch;
          this.mode = "text";
          this.sequence = "";
          if (csi && seq === "200~") {
            this.mode = "paste";
          } else {
            const event =
              csi && seq.startsWith("<") ? mouse(seq) : specialKey(seq);
            if (event) this.emit(event);
          }
        } else if (this.sequence.length < 64) this.sequence += ch;
      } else if (ch === "\x9b") this.mode = "csi";
      else if (/[\x90\x98\x9d-\x9f]/.test(ch)) {
        this.mode = "control";
        this.controlEsc = false;
      } else if (ch === "\r" || ch === "\n")
        this.emit({ type: "key", key: "enter" });
      else if (ch === "\t") this.emit({ type: "key", key: "tab" });
      else if (ch === "\x7f" || ch === "\b")
        this.emit({ type: "key", key: "backspace" });
      else if (ch >= "\x01" && ch <= "\x1a")
        this.emit({
          type: "key",
          key: String.fromCharCode(ch.charCodeAt(0) + 96),
          ctrl: true,
        });
      else if (!/[\x00-\x1f\x7f-\x9f]/.test(ch)) {
        const start = i - 1;
        while (i < data.length && !/[\x00-\x1f\x7f-\x9f]/.test(data[i])) i++;
        this.emit({ type: "text", text: data.slice(start, i), paste: false });
      }
    }
    // Only the bare ESC prefix is ambiguous. Incomplete reports may span
    // arbitrarily slow reads and must never degrade into action keys.
    if (!this.closed && this.mode === "escape") {
      this.timer = setTimeout(() => {
        this.mode = "text";
        this.emit({ type: "key", key: "escape" });
      }, 60);
    }
  }
}
