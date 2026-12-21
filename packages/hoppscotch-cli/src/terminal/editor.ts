import { cells, clean, graphemes, truncate } from "./canvas";
import { UI, Rect, Point, rect, clamp } from "./widgets";

// Column offsets, never UTF-16 indices, drive pointer placement and selection.
function layout(chars: string[], width: number) {
  const lines = [0],
    col = [0];
  let x = 0;
  for (let i = 0; i < chars.length; i++) {
    const g = chars[i],
      size = cells(g);
    if (g === "\n") {
      x = 0;
      lines.push(i + 1);
    } else {
      if (x + size > width) {
        lines.push(i);
        x = 0;
        col[i] = 0;
      }
      x += size;
    }
    col.push(x);
  }
  return { lines, col };
}

export function field(
  ui: UI,
  id: string,
  r: Rect,
  value: string,
  change: (v: string) => void,
  placeholder: string,
  submit?: () => void
) {
  const t = ui.t,
    c = ui.frame,
    active = ui.focus === id,
    multi = r.h > 1;
  const pad = r.w >= 7 ? 1 : 0;
  const width = Math.max(2, r.w - 2 * pad - 1);
  const bg = active
    ? t.surface.selection
    : ui.hover === id
      ? t.surface.raised
      : t.surface.sunken;
  c.fill(r.x, r.y, r.w, r.h, { bg });
  const content = rect(r.x + pad, r.y, width, r.h);
  // Percent-encoded controls are data in query strings. Show their position
  // even in single-line fields and keep the actual values when editing.
  const display = (text: string) =>
    multi
      ? text
      : text.replace(/[\x00-\x1f\x7f-\x9f\p{Bidi_Control}]/gu, (ch) =>
          ch === "\n" ? "↵" : ch === "\t" ? "→" : "�"
        );
  if (!active && !multi) {
    // Most table cells are not being edited; keep them cheap.
    c.text(
      content.x,
      r.y,
      truncate(display(value) || placeholder, width + 1),
      { fg: value ? t.text.primary : t.text.muted },
      width + 1
    );
    ui.add({ id, r, activate: (p) => place(p), input: () => {} });
    return;
  }
  function place(p?: Point) {
    if (p && ui.double) {
      ui.select(id);
      ui.cursor.pos = graphemes(value).length;
      return;
    }
    if (!active && !multi) {
      const chars = graphemes(display(value));
      let x = 0,
        n = 0;
      while (n < chars.length && (!p || x + cells(chars[n]) <= p.x - content.x))
        x += cells(chars[n++]);
      ui.select(id, n);
      if (p)
        ui.drag = (pt) => {
          let length = 0,
            i = 0;
          while (
            i < chars.length &&
            length + cells(chars[i]) <= pt.x - content.x
          )
            length += cells(chars[i++]);
          ui.cursor.pos = i;
          ui.cursor.reveal = true;
        };
      return;
    }
    ui.select(id, p ? locate(p) : chars.length);
    if (p)
      ui.drag = (pt) => {
        ui.cursor.pos = locate(pt);
        ui.cursor.reveal = true;
      };
  }
  const original = graphemes(value);
  const chars = multi ? original : original.map(display);
  const { lines, col } = layout(chars, multi ? width : Infinity);
  const pos = active ? clamp(ui.cursor.pos, chars.length) : 0;
  const anchor = active ? clamp(ui.cursor.anchor, chars.length) : 0;
  const row = lines.findLastIndex((n) => n <= pos);
  const low = Math.min(pos, anchor),
    high = Math.max(pos, anchor);
  const scrollId = "edit-" + id;
  if (active && ui.cursor.reveal && multi) {
    const top = ui.offset(scrollId);
    if (row < top || row >= top + r.h)
      ui.setOffset(scrollId, row < top ? row : row - r.h + 1);
    ui.cursor.reveal = false;
  }
  const top = multi
    ? ui.scroll(scrollId, r, lines.length, () => {
        ui.cursor.reveal = false;
      })
    : 0;
  let left = 0;
  if (!multi && col[pos] > width) {
    left = col[pos] - width;
    if (!col.includes(left)) left++;
  }
  function end(i: number) {
    const next = lines[i + 1];
    return next == null
      ? chars.length
      : next - (chars[next - 1] === "\n" ? 1 : 0);
  }
  function locate(p: Point) {
    const line = clamp(top + p.y - content.y, lines.length - 1);
    const target = p.x - content.x + left;
    const limit = end(line);
    let i = lines[line];
    while (i < limit && col[i] + cells(chars[i]) <= target) i++;
    return i;
  }
  if (!value) c.text(content.x, r.y, placeholder, { fg: t.text.muted }, width);
  for (let j = top; j < Math.min(top + r.h, lines.length); j++) {
    const y = content.y + j - top;
    let x = 0;
    for (let i = lines[j]; i < end(j) && x < width + left; i++) {
      const w = cells(chars[i]);
      if (x >= left && x + w <= width + left) {
        const selected = i >= low && i < high;
        c.text(content.x + x - left, y, chars[i], {
          fg: selected ? t.surface.default : t.text.primary,
          bg: selected ? t.accent : bg,
          reverse: selected && ui.mono,
        });
      }
      x += w;
    }
  }
  if (active && row >= top && row < top + r.h) {
    const glyph = chars[pos];
    c.text(
      content.x + col[pos] - left,
      content.y + row - top,
      (glyph && glyph !== "\n" ? glyph : !value ? placeholder[0] : " ") || " ",
      { bg: t.accent, fg: t.surface.default, reverse: ui.mono }
    );
  }
  function move(n: number, extend = false) {
    n = clamp(n, chars.length);
    ui.cursor = { pos: n, anchor: extend ? anchor : n, reveal: true };
  }
  function replace(s: string, from = low, to = high) {
    const insert = multi ? clean(s) : clean(s).replace(/[\t\n]/g, "");
    const prefix = original.slice(0, from).join("") + insert;
    change(prefix + original.slice(to).join(""));
    const n = graphemes(prefix).length;
    ui.cursor = { pos: n, anchor: n, reveal: true };
  }
  ui.add({
    id,
    r: multi ? { ...r, w: r.w - 1 } : r,
    activate: place,
    input: (e) => {
      if (e.type === "text") return replace(e.text);
      const { key, ctrl, shift } = e;
      if (ctrl) {
        if (key === "a")
          ui.cursor = { pos: chars.length, anchor: 0, reveal: true };
        if (key === "u") replace("", 0, chars.length);
        return;
      }
      if (key === "enter") {
        if (multi) replace("\n");
        else submit?.();
        return;
      }
      if (key === "backspace" || key === "delete") {
        if (low !== high) return replace("");
        const i = key === "backspace" ? pos - 1 : pos;
        if (i >= 0 && i < chars.length) replace("", i, i + 1);
        return;
      }
      if (key === "home") move(lines[row], shift);
      if (key === "end") move(end(row), shift);
      if (key === "left") move(!shift && low !== high ? low : pos - 1, shift);
      if (key === "right") move(!shift && low !== high ? high : pos + 1, shift);
      if (multi && ["up", "down", "pageup", "pagedown"].includes(key)) {
        const dy =
          (key.endsWith("up") ? -1 : 1) * (key.startsWith("page") ? r.h : 1);
        move(
          locate({ x: content.x + col[pos], y: content.y + row - top + dy }),
          shift
        );
      }
    },
  });
}
