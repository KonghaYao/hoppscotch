import { basename, dirname } from "node:path";
import { cells, clean, truncate, wrap } from "./canvas";
import { listDirectory, runCollection, type Entry } from "./collection";
import { field } from "./editor";
import { rect, type Rect, type UI } from "./widgets";

type Target = "collection" | "env";
type Picker = {
  target: Target;
  dir: string;
  entries?: Entry[];
  error?: string;
};
const message = (error: unknown) =>
  error instanceof Error ? error.message : String(error);
const names = { collection: "Collection file", env: "Environment file" };
const files = "collection-files";
const log = "collection-log";
const limit = 128 * 1024;

export class CollectionDialog {
  private input = { collection: "", env: "" };
  private picker?: Picker;
  private directory = process.cwd();
  private controller?: AbortController;
  private disposed = false;
  private status = "";
  private passed = false;
  private follow = true;
  private output = "";
  private clipped = false;
  private wrapped?: { width: number; lines: string[] };

  constructor(
    private ui: UI,
    private redraw: () => void,
    private closeDialog: () => void
  ) {
    ui.select("collection-path");
  }

  dispose() {
    this.disposed = true;
    this.picker = undefined;
    this.controller?.abort();
  }

  private back() {
    this.picker = undefined;
    this.status = "";
    this.ui.select(
      this.input.collection ? "collection-run" : "collection-path"
    );
  }

  private async browse(target: Target, dir = this.directory) {
    const picker: Picker = { target, dir };
    this.picker = picker;
    this.ui.select("");
    this.ui.setOffset(files);
    try {
      picker.entries = (await listDirectory(dir)).filter(
        (entry) => entry.name !== ".."
      );
    } catch (error) {
      picker.error = message(error);
    }
    // A slower directory read must never replace a new selection.
    if (this.picker === picker) this.redraw();
  }

  private append(text: string) {
    if (this.disposed) return;
    this.output += clean(text);
    if (this.output.length > limit) {
      this.output = this.output.slice(-limit);
      this.clipped = true;
    }
    this.wrapped = undefined;
    this.redraw();
  }

  private async run() {
    if (this.controller || this.disposed) return;
    const controller = new AbortController();
    this.controller = controller;
    this.status = "Running…";
    this.passed = this.clipped = false;
    this.follow = true;
    this.output = "";
    this.wrapped = undefined;
    this.ui.select("");
    this.ui.setOffset(log);
    try {
      const exit = await runCollection(this.input, controller.signal, (text) =>
        this.append(text)
      );
      this.passed = exit === 0;
      this.status = (this.passed ? "Passed" : "Failed") + " · Exit " + exit;
    } catch (error) {
      this.status = controller.signal.aborted ? "Cancelled" : "Could not run";
      if (!controller.signal.aborted) this.append("\n" + message(error));
    } finally {
      this.controller = undefined;
      if (!this.disposed) this.redraw();
    }
  }

  render() {
    const { ui } = this;
    const { frame, t } = ui;
    const w = Math.min(86, frame.width - 4);
    const h = Math.min(this.picker || this.status ? 26 : 13, frame.height - 2);
    const box = rect(
      Math.floor((frame.width - w) / 2),
      Math.floor((frame.height - h) / 2),
      w,
      h
    );
    const close = () => {
      if (this.controller) return;
      this.dispose();
      this.closeDialog();
    };
    ui.overlay(box, this.picker ? () => this.back() : close);
    const x = box.x + 2,
      y = box.y + 1,
      width = w - 4;
    const title = this.picker ? names[this.picker.target] : "Collection runner";
    frame.text(x, y, title, { fg: t.accent, bold: true });
    ui.button(
      "collection-close",
      rect(x + width - 7, y, 7),
      "Close",
      close,
      this.controller ? "disabled" : "plain"
    );
    frame.fill(x, y + 1, width, 1, { fg: t.border.dim }, "─");
    const body = rect(x, y + 2, width, h - 4);
    if (this.picker) this.browser(body, this.picker);
    else if (this.status) this.results(body);
    else this.form(body);
  }

  private form({ x, y, w, h }: Rect) {
    const { ui } = this;
    const { frame, t } = ui;
    const row = (target: Target, top: number, placeholder: string) => {
      const id = target + "-path";
      frame.text(x, top, names[target], { bold: true });
      if (this.input[target]) {
        // Keep the selected file identifiable even when the directory itself
        // is longer than the unfocused editor.
        frame.text(
          x + 18,
          top,
          truncate(basename(this.input[target]), w - 28),
          {
            fg: t.text.secondary,
          }
        );
        ui.button(
          id + "-clear",
          rect(x + w - 9, top, 9),
          "Clear",
          () => {
            this.input[target] = "";
            ui.select(id);
          },
          "muted"
        );
      } else if (target === "env") {
        frame.text(x + 18, top, "Optional", { fg: t.text.muted });
      }
      field(
        ui,
        id,
        rect(x, top + 1, w - 10),
        this.input[target],
        (value) => {
          this.input[target] = value;
        },
        placeholder
      );
      ui.button(
        id + "-browse",
        rect(x + w - 9, top + 1, 9),
        "Browse",
        () => this.browse(target),
        "raised"
      );
    };
    row("collection", y, "Path to collection.json");
    row("env", y + 3, "Path to environment.json");
    const bottom = y + h - 1;
    frame.fill(x, bottom - 1, w, 1, { fg: t.border.dim }, "─");
    frame.text(
      x,
      bottom,
      "Only run collections you trust.",
      { fg: t.text.muted },
      w - 11
    );
    ui.button(
      "collection-run",
      rect(x + w - 10, bottom, 10),
      "Run",
      () => this.run(),
      this.input.collection.trim() ? "primary" : "disabled"
    );
  }

  private browser({ x, y, w, h }: Rect, picker: Picker) {
    const { ui } = this;
    const { frame, t } = ui;
    const { dir, entries, target } = picker;
    const parent = dirname(dir);
    ui.button(
      "files-up",
      rect(x, y, 6),
      "Up",
      () => this.browse(target, parent),
      parent === dir ? "disabled" : "raised"
    );
    const path = cells(dir) > w - 7 ? "…/" + basename(dir) : dir;
    frame.text(x + 7, y, truncate(path, w - 7), { fg: t.text.secondary });
    const area = rect(x, y + 2, w, h - 4);
    frame.fill(x, area.y, w, area.h, { bg: t.surface.sunken });
    if (!entries?.length) {
      const note =
        picker.error ||
        (entries ? "No folders or .json files here" : "Loading…");
      frame.text(x + 1, area.y, truncate(note, w - 2), {
        fg: picker.error ? t.status.error : t.text.muted,
      });
    } else {
      const offset = ui.scroll(files, area, entries.length);
      entries.slice(offset, offset + area.h).forEach((entry, i) => {
        const id = files + (i + offset);
        const hot = ui.hover === id || ui.focus === id;
        const selected = this.input[target] === entry.path;
        const top = area.y + i;
        const style = {
          fg: entry.directory ? t.status.running : t.text.primary,
          bg: hot || selected ? t.surface.selection : t.surface.sunken,
          reverse: ui.mono && (hot || selected),
          bold: selected,
        };
        frame.fill(x, top, w - 1, 1, style);
        frame.text(
          x + 1,
          top,
          entry.directory ? "›" : selected ? "✓" : "·",
          style
        );
        frame.text(x + 3, top, truncate(entry.name, w - 5), style);
        ui.add({
          id,
          r: rect(x, top, w - 1),
          hint: entry.path,
          activate: () => {
            if (entry.directory) return void this.browse(target, entry.path);
            this.input[target] = entry.path;
            this.directory = dir;
            this.back();
          },
        });
      });
    }
    ui.button(
      "files-back",
      rect(x, y + h - 1, 8),
      "Back",
      () => this.back(),
      "raised"
    );
    frame.text(x + 10, y + h - 1, "Select a local .json file", {
      fg: t.text.muted,
    });
  }

  private results({ x, y, w, h }: Rect) {
    const { ui, controller } = this;
    const { frame, t } = ui;
    const status = controller?.signal.aborted ? "Cancelling…" : this.status;
    const fg = controller
      ? t.status.running
      : this.passed
        ? t.status.success
        : t.status.error;
    frame.text(x, y, status, { fg, bold: true });
    frame.text(x + 19, y, truncate(basename(this.input.collection), w - 19), {
      fg: t.text.muted,
    });
    const area = rect(x, y + 1, w, h - 3);
    frame.fill(x, area.y, w, area.h, { bg: t.surface.sunken });
    const width = w - 3;
    if (this.wrapped?.width !== width) {
      const prefix = this.clipped ? "[Earlier output omitted]\n" : "";
      this.wrapped = { width, lines: wrap(prefix + this.output, width) };
    }
    const { lines } = this.wrapped;
    const max = Math.max(0, lines.length - area.h);
    if (this.follow) ui.setOffset(log, max);
    const offset = ui.scroll(log, area, lines.length, () => {
      this.follow = ui.offset(log) >= max;
    });
    lines.slice(offset, offset + area.h).forEach((line, i) => {
      frame.text(x + 1, area.y + i, line, {}, width);
    });
    const bottom = y + h - 1;
    if (controller) {
      frame.text(x, bottom, "Running hopp test", { fg: t.text.muted });
      ui.button(
        "collection-cancel",
        rect(x + w - 12, bottom, 12),
        "Cancel",
        () => controller.abort(),
        "danger"
      );
    } else {
      ui.button(
        "collection-back",
        rect(x, bottom, 8),
        "Back",
        () => this.back(),
        "raised"
      );
      ui.button(
        "collection-again",
        rect(x + w - 12, bottom, 12),
        "Run again",
        () => this.run(),
        "primary"
      );
    }
  }
}
