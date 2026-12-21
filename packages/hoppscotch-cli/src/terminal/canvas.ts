export type Style = {
  fg?: string;
  bg?: string;
  bold?: boolean;
  underline?: boolean;
  reverse?: boolean;
};

const segmenter = new Intl.Segmenter("en", { granularity: "grapheme" });
const ascii = /^[\x20-\x7e]*$/;

// Drop complete CSI and OSC sequences, then neutralize even malformed controls.
// The OSC body excludes the introducers to keep repeated incomplete escapes linear.
export function clean(s: string): string {
  return s
    .toWellFormed()
    .replace(/(?:\x1b\]|\x9d)[^\x07\x1b\x9c\x9d]*(?:\x07|\x1b\\|\x9c)/g, "")
    .replace(/(?:\x1b\[|\x9b)[0-?]*[ -/]*[@-~]/g, "")
    .replace(/[\x00-\x08\x0b-\x1f\x7f-\x9f\p{Bidi_Control}]/gu, "");
}

export function graphemes(s: string): string[] {
  if (ascii.test(s)) return s.split("");
  return Array.from(segmenter.segment(s), (part) => part.segment);
}

// Treat ambiguous symbols (including box drawing and arrows) as narrow.
// Test emoji presentation on the entire cluster, so ZWJ sequences, flags,
// skin tones and keycaps occupy one two-cell slot.
const wide =
  /^[\u1100-\u115f\u2329\u232a\u2e80-\u303e\u3040-\ua4cf\ua960-\ua97c\uac00-\ud7a3\uf900-\ufaff\ufe10-\ufe19\ufe30-\ufe6f\uff01-\uff60\uffe0-\uffe6\u{16fe0}-\u{18dff}\u{1aff0}-\u{1b2ff}\u{1f200}-\u{1f251}\u{20000}-\u{3fffd}]/u;

function span(glyph: string): number {
  if (glyph.length === 1 && glyph.charCodeAt(0) < 127) return 1;
  if (/^[\p{Mark}\p{Cf}]+$/u.test(glyph)) return 0;
  return wide.test(glyph) || /[\p{Emoji_Presentation}\ufe0f\u20e3]/u.test(glyph)
    ? 2
    : 1;
}

function singleLine(s: string): string {
  return clean(s).split("\n", 1)[0].replace(/\t/g, "  ");
}

export function cells(s: string): number {
  if (ascii.test(s)) return s.length;
  let width = 0;
  for (const { segment } of segmenter.segment(singleLine(s))) {
    width += span(segment);
  }
  return width;
}

function prefix(s: string, width: number): string {
  if (width <= 0) return "";
  if (ascii.test(s)) return s.slice(0, width);
  let out = "";
  for (const { segment } of segmenter.segment(s)) {
    width -= span(segment);
    if (width < 0) break;
    out += segment;
  }
  return out;
}

export function truncate(s: string, width: number, ellipsis = "…"): string {
  const line = singleLine(s);
  const clipped = prefix(line, width);
  if (line === clipped || !ellipsis) return clipped;
  const suffix = prefix(singleLine(ellipsis), width);
  return prefix(clipped, width - cells(suffix)) + suffix;
}

export function wrap(s: string, width: number): string[] {
  const cols = Math.max(1, Math.floor(width));
  const rows: string[] = [];
  for (const line of clean(s).replace(/\t/g, "  ").split("\n")) {
    if (ascii.test(line)) {
      if (!line) rows.push("");
      for (let i = 0; i < line.length; i += cols) {
        rows.push(line.slice(i, i + cols));
      }
      continue;
    }
    let row = "";
    let used = 0;
    for (const { segment } of segmenter.segment(line)) {
      const n = span(segment);
      if (!n) continue;
      if (used && used + n > cols) {
        rows.push(row);
        row = "";
        used = 0;
      }
      row += n > cols ? "�" : segment;
      used += Math.min(n, cols);
    }
    rows.push(row);
  }
  return rows;
}

function sgr(style: Style, color: boolean): string {
  const codes = [0];
  if (style.bold) codes.push(1);
  if (style.underline) codes.push(4);
  if (style.reverse) codes.push(7);
  if (color) {
    const colors = [
      [38, style.fg],
      [48, style.bg],
    ] as const;
    for (const [code, hex] of colors) {
      if (!hex || !/^#[0-9a-f]{6}$/i.test(hex)) continue;
      const value = parseInt(hex.slice(1), 16);
      codes.push(code, 2, value >> 16, (value >> 8) & 255, value & 255);
    }
  }
  return "\x1b[" + codes.join(";") + "m";
}

// An empty glyph marks the second cell of a wide character. Breaking either
// edge of a paint region must also clear the other half of that character.
type Cell = { glyph: string; paint: string; bg?: string };

function splitAt(row: Cell[], x: number) {
  if (row[x]?.glyph !== "") return;
  row[x - 1] = { ...row[x - 1], glyph: " " };
  row[x] = { ...row[x], glyph: " " };
}

export class Canvas {
  readonly width: number;
  readonly height: number;
  private readonly base: Style;
  private readonly color = !process.env.NO_COLOR;
  private readonly rows: Cell[][];
  private readonly encoded: (string | undefined)[] = [];

  constructor(width: number, height: number, base: Style = {}) {
    this.width = Math.max(0, Math.floor(width));
    this.height = Math.max(0, Math.floor(height));
    this.base = { ...base };
    const blank = { glyph: " ", bg: base.bg, paint: sgr(base, this.color) };
    this.rows = Array.from({ length: this.height }, () =>
      Array<Cell>(this.width).fill(blank)
    );
  }

  fill(x: number, y: number, w: number, h: number, style: Style, char = " ") {
    x = Math.floor(x);
    y = Math.floor(y);
    const left = Math.max(0, x);
    const right = Math.min(this.width, x + Math.floor(w));
    if (right <= left) return;
    const merged = { ...this.base, ...style };
    const blank = { glyph: " ", paint: sgr(merged, this.color), bg: merged.bg };
    const glyph = graphemes(singleLine(char))[0] || " ";
    const size = span(glyph);
    const cell = size ? { ...blank, glyph } : blank;
    const tail = { ...blank, glyph: "" };
    for (let i = Math.max(0, y); i < Math.min(y + h, this.height); i++) {
      const row = this.rows[i];
      splitAt(row, left);
      splitAt(row, right);
      row.fill(size === 2 ? blank : cell, left, right);
      if (size === 2) {
        for (let col = left + ((left - x) % 2); col + 1 < right; col += 2) {
          row[col] = cell;
          row[col + 1] = tail;
        }
      }
      this.encoded[i] = undefined;
    }
  }

  text(
    x: number,
    y: number,
    text: string,
    style: Style = {},
    maxWidth = this.width - x
  ) {
    x = Math.floor(x);
    y = Math.floor(y);
    const row = this.rows[y];
    const right = Math.min(this.width, x + maxWidth);
    if (!row || x >= right || right <= 0) return;
    this.encoded[y] = undefined;
    const line = singleLine(text);
    let paint = "";
    let bg: string | undefined;
    const parts = ascii.test(line)
      ? line.slice(0, right - x)
      : segmenter.segment(line);
    for (const part of parts) {
      const glyph = typeof part === "string" ? part : part.segment;
      const n = span(glyph);
      if (!n) continue;
      if (x + n > right) break;
      if (x >= 0) {
        splitAt(row, x);
        splitAt(row, x + n);
        const background = style.bg ?? row[x].bg;
        if (!paint || bg !== background) {
          bg = background;
          paint = sgr({ ...this.base, ...style, bg }, this.color);
        }
        row[x] = { glyph, paint, bg };
        if (n === 2) row[x + 1] = { glyph: "", paint, bg };
      }
      x += n;
    }
  }

  plain(): string[] {
    return this.rows.map((row) => row.map((cell) => cell.glyph).join(""));
  }

  private line(y: number): string {
    const cached = this.encoded[y];
    if (cached !== undefined) return cached;
    let paint = "";
    let result = "";
    for (const cell of this.rows[y]) {
      if (paint !== cell.paint) {
        paint = cell.paint;
        result += paint;
      }
      result += cell.glyph;
    }
    this.encoded[y] = result;
    return result;
  }

  render(previous?: Canvas): string {
    const sameSize =
      previous?.width === this.width && previous.height === this.height;
    let out = "";
    for (let y = 0; y < this.height; y++) {
      const line = this.line(y);
      if (!line || (sameSize && previous.line(y) === line)) continue;
      out += "\x1b[" + (y + 1) + ";1H" + line;
    }
    // Painting the last column must never advance or scroll the terminal.
    return out ? "\x1b[?7l" + out + "\x1b[0m\x1b[?7h" : "";
  }
}
