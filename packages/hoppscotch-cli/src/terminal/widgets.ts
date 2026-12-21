// Adapted from Peri's button.rs, tabs.rs and scrollbar.rs (Apache-2.0).
// See PERI-NOTICE. Rendering and hit testing share a single cell grid.
import { Canvas, cells, truncate, type Style } from "./canvas";
import dark from "./peri/dark.json";
import light from "./peri/light.json";
import type { InputEvent } from "./input";

export type Point = { x: number; y: number };
export type Rect = Point & { w: number; h: number };
export function rect(x: number, y: number, w: number, h = 1): Rect {
  return { x, y, w, h };
}
export const clamp = (n: number, max: number) => Math.max(0, Math.min(n, max));
const within = (r: Rect, p: Point) =>
  p.x >= r.x && p.y >= r.y && p.x < r.x + r.w && p.y < r.y + r.h;
export type Typing = Exclude<InputEvent, { type: "mouse" }>;
interface Control {
  id: string;
  r: Rect;
  hint?: string;
  activate?: (p?: Point) => void;
  input?: (key: Typing) => void;
  scroll?: (delta: number) => void;
  focusable?: boolean;
}
type Tone =
  | "primary"
  | "plain"
  | "muted"
  | "danger"
  | "tab"
  | "selected"
  | "raised"
  | "disabled";
export class UI {
  light = false;
  get t() {
    return (this.light ? light : dark).semantic;
  }
  get mono() {
    return !!process.env.NO_COLOR;
  }
  frame!: Canvas;
  focus = "";
  hover = "";
  pressed = "";
  cursor = { pos: 0, anchor: 0, reveal: true };
  drag?: (p: Point) => void;
  private targets: Control[] = [];
  private pointer?: Point;
  private lastClick?: { id: string; at: number; pt: Point };
  double = false;
  private dismiss?: () => void;
  private offsets = new Map<string, number>();

  begin(width: number, height: number) {
    this.targets = [];
    this.dismiss = undefined;
    this.frame = new Canvas(width, height, {
      fg: this.t.text.primary,
      bg: this.t.surface.default,
    });
  }
  add(c: Control) {
    if (c.r.w > 0 && c.r.h > 0) this.targets.push(c);
  }
  // Discard the background interaction map when presenting a popup.
  overlay(r: Rect, dismiss: () => void) {
    this.targets = [];
    this.dismiss = dismiss;
    this.add({
      id: "overlay",
      r: rect(0, 0, this.frame.width, this.frame.height),
      activate: dismiss,
      focusable: false,
    });
    this.add({ id: "dialog", r, focusable: false });
    this.frame.fill(r.x, r.y, r.w, r.h, { bg: this.t.surface.popup });
    const edge = { fg: this.t.border.default };
    for (const y of [r.y, r.y + r.h - 1])
      this.frame.fill(r.x, y, r.w, 1, edge, "─");
    for (const x of [r.x, r.x + r.w - 1])
      this.frame.fill(x, r.y, 1, r.h, edge, "│");
    this.frame.text(r.x, r.y, "╭", edge);
    this.frame.text(r.x + r.w - 1, r.y, "╮", edge);
    this.frame.text(r.x, r.y + r.h - 1, "╰", edge);
    this.frame.text(r.x + r.w - 1, r.y + r.h - 1, "╯", edge);
  }
  private at(p: Point, wheel = false) {
    return this.targets.findLast(
      (c) => within(c.r, p) && (!wheel || !!c.scroll)
    );
  }
  get hint() {
    return (
      (this.pointer && this.at(this.pointer)?.hint) ||
      this.targets.find((c) => c.id === this.focus)?.hint
    );
  }
  select(id: string, pos = 0) {
    this.focus = id;
    this.cursor = { pos, anchor: pos, reveal: true };
  }
  dispatch(e: InputEvent): boolean {
    if (e.type === "mouse") {
      if (e.action === "wheel") {
        const target = this.at(e, true);
        if (!target) return false;
        target.scroll!(3 * e.delta);
        return true;
      }
      this.pointer = e;
      const target = this.at(e);
      const old = this.hover;
      this.hover = target?.id || "";
      if (e.action === "move") {
        if (e.button === 0 && this.drag) {
          this.lastClick = undefined;
          this.drag(e);
          return true;
        }
        return old !== this.hover;
      }
      if (e.button !== 0) return false;
      this.drag = undefined;
      if (e.action === "up") {
        this.pressed = "";
        return true;
      }
      this.pressed = this.hover;
      const last = this.lastClick,
        at = Date.now();
      this.double =
        !!last &&
        last.id === this.hover &&
        at - last.at < 380 &&
        last.pt.x === e.x &&
        last.pt.y === e.y;
      this.lastClick = this.double ? undefined : { id: this.hover, pt: e, at };
      if (target?.focusable !== false && target?.activate)
        this.focus = target.id;
      else if (!target) this.focus = "";
      target?.activate?.(e);
      return true;
    }
    this.lastClick = undefined;
    this.double = false;
    const active = this.targets.find((t) => t.id === this.focus);
    if (e.type === "key") {
      if (e.key === "escape") {
        if (this.dismiss) this.dismiss();
        else this.focus = "";
        return true;
      }
      if (e.key === "tab") {
        const order = this.targets.filter(
          (t) => !!t.activate && t.focusable !== false
        );
        if (!order.length) return false;
        const idx = order.findIndex((c) => c.id === this.focus);
        const next =
          order[
            idx < 0
              ? e.shift
                ? order.length - 1
                : 0
              : (idx + (e.shift ? -1 : 1) + order.length) % order.length
          ];
        this.select(next.id);
        if (next.input) next.activate?.();
        return true;
      }
      if (e.key === "enter" && !active?.input && active?.activate) {
        active.activate();
        return true;
      }
    }
    if (active?.input) {
      active.input(e);
      return true;
    }
    // A scrolled-out editor no longer owns a visible target. Never turn its
    // next character or Enter into a command.
    if (this.focus && !active) return true;
    if (e.type === "text" && !e.paste && e.text === " " && active?.activate) {
      active.activate();
      return true;
    }
    return false;
  }
  button(
    id: string,
    r: Rect,
    label: string,
    action: () => void,
    tone: Tone = "plain",
    hint?: string,
    fg?: string
  ) {
    const t = this.t,
      hot = this.hover === id,
      focused = this.focus === id,
      down = this.pressed === id;
    let style: Style = { fg: fg ?? t.text.primary };
    switch (tone) {
      case "primary":
        style = {
          bg: t.accent,
          fg: t.surface.default,
          bold: true,
          reverse: this.mono,
        };
        break;
      case "raised":
        style = { ...style, bg: t.surface.raised, bold: true };
        break;
      case "danger":
        style = { fg: t.status.error, bold: true };
        break;
      case "disabled":
        style = { fg: t.text.dim };
        break;
      case "muted":
      case "tab":
        style = { fg: t.text.muted };
        break;
      case "selected":
        style = {
          fg: t.text.primary,
          bg: t.surface.selection,
          bold: true,
          reverse: this.mono,
        };
        break;
    }
    if (tone !== "disabled") {
      if (hot || focused)
        style =
          tone === "primary" || tone === "selected"
            ? { ...style, underline: true }
            : {
                fg: t.accent,
                bg: t.surface.raised,
                underline: true,
                bold: true,
              };
      if (down)
        style = {
          fg: t.accent,
          bg: t.surface.default,
          bold: true,
          underline: true,
        };
      this.add({ id, r, activate: action, hint });
    }
    const labelText = truncate(label, r.w);
    if (style.bg || style.reverse) this.frame.fill(r.x, r.y, r.w, r.h, style);
    this.frame.text(
      r.x + Math.floor((r.w - cells(labelText)) / 2),
      r.y + Math.floor(r.h / 2),
      labelText,
      style,
      r.w
    );
  }
  tabs(
    id: string,
    x: number,
    y: number,
    labels: string[],
    active: number,
    change: (i: number) => void
  ) {
    labels.forEach((s, i) => {
      const width = cells(s) + 2;
      this.button(
        id + i,
        rect(x, y, width),
        s,
        () => change(i),
        i === active ? "selected" : "tab"
      );
      x += width + 1;
    });
    return x;
  }
  offset(id: string) {
    return this.offsets.get(id) || 0;
  }
  setOffset(id: string, offset = 0) {
    this.offsets.set(id, Math.max(0, offset));
  }
  // The thumb and the drag projection share the same rounded travel span.
  scroll(id: string, r: Rect, total: number, changed?: () => void) {
    const max = Math.max(0, total - r.h);
    const offset = clamp(this.offset(id), max);
    this.setOffset(id, offset);
    const go = (n: number) => {
      this.setOffset(id, clamp(n, max));
      changed?.();
    };
    const by = (d: number) => go(offset + d);
    this.add({ id, r, scroll: by, focusable: false });
    if (!max || r.h < 1) return offset;
    const arrows = r.h >= 4 ? 1 : 0;
    const track = r.h - 2 * arrows;
    const len = Math.max(
      1,
      Math.min(track - 1, Math.round((r.h * track) / total))
    );
    const span = track - len;
    const start = Math.round((offset * span) / max);
    const x = r.x + r.w - 1,
      top = r.y + arrows;
    const c = this.frame,
      t = this.t;
    c.fill(
      x,
      top,
      1,
      track,
      { bg: t.surface.raised, fg: t.border.default },
      "│"
    );
    c.fill(x, top + start, 1, len, {
      bg: this.hover === id + "-bar" ? t.accent : t.text.muted,
      reverse: this.mono,
    });
    if (arrows) {
      c.text(x, r.y, "▲", { fg: t.text.muted });
      c.text(x, r.y + r.h - 1, "▼", { fg: t.text.muted });
    }
    this.add({
      id: id + "-bar",
      r: rect(x, r.y, 1, r.h),
      focusable: false,
      activate: (p) => {
        if (!p) return;
        const cell = p.y - top;
        if (cell < 0 || cell >= track) return by(cell < 0 ? -1 : 1);
        const grab = cell - start;
        if (grab < 0 || grab >= len) return by(grab < 0 ? -r.h : r.h);
        if (span > 0)
          this.drag = (pt) => {
            const next = clamp(pt.y - top - grab, span);
            go(next === start ? offset : Math.round((next * max) / span));
          };
      },
    });
    return offset;
  }
}
