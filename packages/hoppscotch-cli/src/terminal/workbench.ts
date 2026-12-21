import { cells, clean, truncate, wrap, graphemes } from "./canvas";
import { UI, rect, clamp, type Rect } from "./widgets";
import { field } from "./editor";
import type { InputEvent } from "./input";
import {
  getParams,
  setParams,
  methods,
  sendRequest,
  type Pair,
  type RequestDraft,
  type Result,
} from "./request";
import { CollectionDialog } from "./collectionDialog";

const blank = (): Pair => ({ key: "", value: "", enabled: true });
const fresh = (url = ""): RequestDraft => ({
  url,
  method: "GET",
  headers: [],
  body: "",
});
const errorText = (e: unknown) => (e instanceof Error ? e.message : String(e));
type History = { draft: RequestDraft; status: number; params: Pair[] };
type Cached = { text: string; width: number; rows: string[] };

export class Workbench {
  readonly ui = new UI();
  draft: RequestDraft;
  private params: Pair[];
  private requestTab = 0;
  private responseTab = 0;
  private response?: Result;
  private cache?: Cached;
  private failure = "";
  private copied = false;
  private notice = "";
  private busy?: AbortController;
  private history: History[] = [];
  private popup?: "method" | "history";
  private collection?: CollectionDialog;
  private split = 0.45;
  private columns = 0;
  private rows = 0;
  private disposed = false;

  constructor(
    url: string,
    private redraw: () => void,
    private quit: () => void,
    private copy?: (text: string) => void
  ) {
    this.draft = fresh(clean(url).trim());
    this.params = getParams(this.draft.url);
    if (!url) this.ui.select("url");
  }

  dispose() {
    this.disposed = true;
    this.stop();
    this.collection?.dispose();
  }

  input(e: InputEvent) {
    if (this.disposed) return false;
    if (this.rows < 16 || this.columns < 56) {
      if (e.type === "key" && e.key === "escape") this.quit();
      return this.ui.dispatch(e);
    }
    if (
      e.type === "key" &&
      e.key === "escape" &&
      !this.popup &&
      !this.collection &&
      this.busy
    ) {
      this.stop();
      return true;
    }
    if (this.ui.dispatch(e)) return true;
    if (this.collection || this.popup) return false;
    if (e.type === "key" && e.key === "enter" && !this.busy) {
      void this.send();
      return true;
    }
    if (e.type === "text" && !e.paste && e.text === "q") {
      this.quit();
      return true;
    }
    return false;
  }

  private reset(draft: RequestDraft, params: Pair[] = []) {
    this.stop();
    this.draft = structuredClone(draft);
    this.params = structuredClone(params);
    this.popup = undefined;
    this.requestTab = 0;
    this.clearResponse();
    this.ui.setOffset("pairs0");
    this.ui.setOffset("pairs1");
    this.ui.setOffset("edit-body");
    this.ui.select("url", graphemes(draft.url).length);
  }
  private clearResponse() {
    this.copied = false;
    this.response = undefined;
    this.cache = undefined;
    this.failure = "";
    this.notice = "";
    this.ui.setOffset("response");
    this.responseTab = 0;
  }
  private stop() {
    if (!this.busy) return;
    this.busy.abort();
    this.busy = undefined;
    this.notice = "Request cancelled";
  }
  private async send() {
    if (this.busy) return;
    this.clearResponse();
    const draft = structuredClone(this.draft);
    const params = structuredClone(this.params);
    if (!draft.url.trim()) {
      this.ui.select("url");
      this.failure = "Enter a URL to send a request.";
      return;
    }
    const job = new AbortController();
    this.busy = job;
    try {
      const data = await sendRequest(draft, job.signal);
      if (job !== this.busy) return;
      this.response = data;
      this.history.unshift({ draft, params, status: data.status });
      this.history.length = Math.min(24, this.history.length);
      this.ui.setOffset("history");
    } catch (e) {
      if (job === this.busy) this.failure = errorText(e);
    } finally {
      if (job === this.busy) {
        this.busy = undefined;
        this.redraw();
      }
    }
  }

  render(w: number, h: number) {
    this.columns = w;
    this.rows = h;
    const { ui } = this;
    ui.begin(w, h);
    const { frame: c, t } = ui;
    if (w < 56 || h < 16) {
      c.text(1, 0, "Hoppscotch", { fg: t.accent, bold: true });
      c.text(1, 2, "Resize to at least 56 × 16", { fg: t.text.muted });
      ui.button("quit", rect(0, h - 1, 6), "Quit", this.quit, "danger");
      return c;
    }
    const side = w >= 106 ? Math.min(30, Math.floor(w * 0.21)) : 0;
    const x = side + 1,
      width = w - x - 1;
    this.toolbar(w, !!side);
    if (side) {
      c.fill(0, 1, side - 1, h - 2, { bg: t.surface.sunken });
      c.fill(side - 1, 1, 1, h - 2, { fg: t.border.dim }, "│");
      this.recent(rect(0, 2, side - 1, h - 3));
    }
    this.address(rect(x, 2, width));
    if (width >= 112) {
      const col = x + Math.floor(width * 0.48);
      this.request(rect(x, 4, col - x - 1, h - 6));
      c.fill(col, 4, 1, h - 6, { fg: t.border.dim }, "│");
      this.result(rect(col + 2, 4, x + width - col - 2, h - 6));
    } else {
      const available = h - 6;
      const offset = Math.max(
        4,
        Math.min(available - 6, Math.floor(available * this.split))
      );
      const y = 4 + offset;
      this.request(rect(x, 4, width, offset));
      const line = rect(x, y, width);
      const tone = ui.hover === "divider" ? t.accent : t.border.default;
      c.fill(x, y, width, 1, { fg: tone }, "─");
      c.text(x + Math.floor(width / 2) - 1, y, " ━ ", { fg: tone });
      ui.add({
        id: "divider",
        r: line,
        focusable: false,
        hint: "Drag to resize the request and response panels",
        activate: () => {
          ui.drag = (p) => {
            this.split = Math.max(0.15, Math.min(0.85, (p.y - 4) / available));
          };
        },
      });
      this.result(rect(x, y + 1, width, h - y - 2));
    }
    if (this.popup === "method") this.methodMenu(x);
    if (this.popup === "history") {
      const box = rect(Math.floor((w - 50) / 2), 2, 50, h - 4);
      ui.overlay(box, () => {
        this.popup = undefined;
      });
      this.recent(rect(box.x + 1, box.y + 1, box.w - 2, box.h - 2), true);
    }
    this.collection?.render();
    c.fill(0, h - 1, w, 1, { bg: t.surface.raised });
    const hint =
      ui.hint ||
      (this.collection
        ? "Choose a trusted local collection"
        : this.popup
          ? "Click outside to close"
          : this.busy
            ? "Request in progress"
            : this.notice ||
              "Click to edit   ·   Scroll inside a panel   ·   Tab to navigate");
    c.text(2, h - 1, truncate(hint, w - 18), { fg: t.text.secondary });
    c.text(w - 14, h - 1, "Session only", { fg: t.text.muted });
    return c;
  }

  private toolbar(w: number, side: boolean) {
    const { ui } = this,
      { frame: c, t } = ui;
    c.fill(0, 0, w, 1, { bg: t.surface.sunken });
    c.text(1, 0, "◆", { fg: t.accent });
    c.text(3, 0, "Hoppscotch", { bold: true });
    ui.button(
      "new",
      rect(15, 0, 6),
      "+ New",
      () => this.reset(fresh()),
      "raised",
      "Start a blank request"
    );
    ui.button(
      "open",
      rect(22, 0, 12),
      "Collection",
      () => {
        this.collection = new CollectionDialog(ui, this.redraw, () => {
          this.collection?.dispose();
          this.collection = undefined;
          ui.select("open");
        });
      },
      "raised",
      "Run a collection with an optional environment"
    );
    if (!side)
      ui.button(
        "history-open",
        rect(35, 0, 9),
        "History",
        () => {
          this.popup = "history";
        },
        "raised",
        "Reopen a request from this session"
      );
    ui.button(
      "theme",
      rect(w - 12, 0, 6),
      ui.light ? "Dark" : "Light",
      () => {
        ui.light = !ui.light;
      },
      "muted",
      "Switch between Peri light and dark"
    );
    ui.button(
      "quit",
      rect(w - 6, 0, 6),
      "Quit",
      this.quit,
      "danger",
      "Close the workbench"
    );
  }

  private address(r: Rect) {
    const { ui, draft } = this,
      t = ui.t;
    ui.button(
      "method",
      rect(r.x, r.y, 11),
      draft.method + " ▾",
      () => {
        this.popup = "method";
      },
      "raised",
      "Choose an HTTP method",
      this.methodColor(draft.method)
    );
    field(
      ui,
      "url",
      rect(r.x + 12, r.y, r.w - 26),
      draft.url,
      (url) => {
        const query = (s: string) =>
          s.split("#", 1)[0].split("?").slice(1).join("?");
        if (query(draft.url) !== query(url)) {
          const next = getParams(url);
          this.params.forEach((p, i) => {
            if (!p.enabled) next.splice(i, 0, p);
          });
          this.params = next;
          ui.setOffset("pairs0");
        }
        draft.url = url;
      },
      "Enter a URL or paste an endpoint",
      () => void this.send()
    );
    ui.button(
      "clear-url",
      rect(r.x + r.w - 14, r.y, 3),
      "×",
      () => {
        draft.url = "";
        this.params = [];
        ui.select("url");
      },
      "muted",
      "Clear URL and query parameters"
    );
    ui.button(
      "send",
      rect(r.x + r.w - 10, r.y, 10),
      this.busy ? "Cancel" : "Send  →",
      () => {
        if (this.busy) this.stop();
        else void this.send();
      },
      this.busy ? "danger" : "primary",
      this.busy ? "Abort this request" : "Send this HTTP request"
    );
  }
  private methodColor(method: string) {
    const s = this.ui.t.status;
    return method === "GET"
      ? s.success
      : method === "DELETE"
        ? s.error
        : method === "POST"
          ? s.warning
          : s.running;
  }
  private methodMenu(x: number) {
    const { ui } = this;
    const hide = () => {
      this.popup = undefined;
      ui.select("method");
    };
    ui.overlay(rect(x, 3, 15, methods.length + 2), hide);
    methods.forEach((m, i) =>
      ui.button(
        "pick-" + m,
        rect(x + 1, 4 + i, 13),
        m,
        () => {
          this.draft.method = m;
          hide();
        },
        this.draft.method === m ? "selected" : "plain",
        undefined,
        this.methodColor(m)
      )
    );
  }

  private request({ x, y, w, h }: Rect) {
    const { ui, draft } = this,
      { frame: c, t } = ui;
    const query = this.requestTab === 0;
    const data = query ? this.params : draft.headers;
    ui.tabs(
      "req",
      x,
      y,
      ["Params", "Headers", "Body"],
      this.requestTab,
      (i) => {
        this.requestTab = i;
      }
    );
    if (this.requestTab === 2) {
      const isRead = draft.method === "GET" || draft.method === "HEAD";
      if (isRead) {
        c.text(
          x,
          y + 1,
          "Body ignored for " + draft.method + ". Choose POST to send it.",
          { fg: t.status.warning },
          w
        );
      } else {
        const json = draft.headers.find(
          (p) => p.key.toLowerCase() === "content-type" && p.enabled
        );
        c.text(x + 1, y + 1, truncate(json?.value || "Raw body", w - 4), {
          fg: t.text.muted,
        });
      }
      ui.button(
        "as-json",
        rect(x + w - 19, y, 10),
        "Use JSON",
        () => {
          let header = draft.headers.find(
            (p) => p.key.toLowerCase() === "content-type"
          );
          if (!header) {
            header = blank();
            draft.headers.push(header);
          }
          Object.assign(header, {
            key: "Content-Type",
            value: "application/json",
            enabled: true,
          });
          ui.select("body");
        },
        "raised",
        "Set Content-Type to application/json"
      );
      ui.button(
        "clear-body",
        rect(x + w - 8, y, 8),
        "Clear",
        () => {
          draft.body = "";
          ui.select("body");
        },
        "muted",
        "Clear request body"
      );
      field(
        ui,
        "body",
        rect(x, y + 2, w, h - 2),
        draft.body,
        (v) => {
          draft.body = v;
        },
        "Request body"
      );
      return;
    }
    const scope = "pairs" + this.requestTab;
    const visible = h - 2;
    ui.button(
      "add",
      rect(x + w - 11, y, 11),
      "+ Add row",
      () => {
        data.push(blank());
        ui.setOffset(scope, data.length - visible);
        ui.select(scope + "k" + (data.length - 1));
      },
      "raised",
      "Add an editable " + (query ? "parameter" : "request header")
    );
    const left = x + 5;
    const mid = left + Math.floor((w - 10) * 0.38);
    const heading = { fg: t.text.muted };
    c.text(x + 1, y + 1, "On", heading);
    c.text(left + 1, y + 1, query ? "Parameter" : "Header name", heading);
    c.text(mid + 1, y + 1, "Value", heading);
    const count =
      data.length +
      (data.length === 0 || data.at(-1)?.key || data.at(-1)?.value ? 1 : 0);
    const off = ui.scroll(scope, rect(x, y + 2, w, visible), count);
    for (let j = 0; j < Math.min(visible, count - off); j++) {
      const i = off + j,
        row = data[i] ?? blank(),
        ry = y + 2 + j;
      const sync = () => {
        if (query) draft.url = setParams(draft.url, data);
      };
      const set = (k: "key" | "value", v: string) => {
        data[i] = row;
        row[k] = v;
        sync();
      };
      ui.button(
        scope + "on" + i,
        rect(x, ry, 4),
        row.enabled ? "[✓]" : "[ ]",
        () => {
          data[i] = row;
          row.enabled = !row.enabled;
          sync();
        },
        "plain",
        row.enabled ? "Exclude this row" : "Include this row",
        row.enabled ? t.status.success : t.text.muted
      );
      field(
        ui,
        scope + "k" + i,
        rect(left, ry, mid - left - 1),
        row.key,
        (v) => set("key", v),
        query ? "Key" : "Name",
        () => ui.select(scope + "v" + i)
      );
      field(
        ui,
        scope + "v" + i,
        rect(mid, ry, x + w - 5 - mid),
        row.value,
        (v) => set("value", v),
        "Value"
      );
      if (i < data.length)
        ui.button(
          scope + "del" + i,
          rect(x + w - 5, ry, 4),
          "×",
          () => {
            data.splice(i, 1);
            sync();
          },
          "muted",
          "Remove this row"
        );
    }
  }

  private recent({ x, y, w, h }: Rect, popup = false) {
    const { ui } = this,
      { frame: c, t } = ui;
    c.text(x + 2, y, "History", { bold: true });
    if (popup)
      ui.button(
        "close-history",
        rect(x + w - 8, y, 7),
        "Close",
        () => {
          this.popup = undefined;
        },
        "muted"
      );
    if (this.history.length)
      ui.button(
        "clear-history",
        rect(x + w - (popup ? 16 : 8), y, 7),
        "Clear",
        () => {
          this.history = [];
          ui.setOffset("history");
        },
        "muted",
        "Forget recent requests"
      );
    if (!this.history.length) {
      c.text(x + 2, y + 2, "No requests yet", { fg: t.text.muted });
      c.text(x + 2, y + 3, "Sent requests", { fg: t.text.muted });
      c.text(x + 2, y + 4, "appear here.", { fg: t.text.muted });
      return;
    }
    const page = Math.floor((h - 2) / 3);
    const start = ui.scroll(
      "history",
      rect(x, y + 2, w, Math.max(1, page * 3)),
      this.history.length * 3
    );
    for (let i = Math.floor(start / 3); i < this.history.length; i++) {
      const { draft, status, params } = this.history[i];
      const ry = y + 2 + i * 3 - start;
      if (ry + 1 >= y + h) break;
      if (ry < y + 2) continue;
      const id = "recent-" + i;
      const focused = ui.hover === id || ui.focus === id;
      const r = rect(x, ry, w - 1, 2);
      if (focused)
        c.fill(x, ry, w - 1, 2, { bg: t.surface.selection, reverse: ui.mono });
      c.text(x + 2, ry, draft.method, {
        fg: this.methodColor(draft.method),
        bold: true,
      });
      const url = new URL(draft.url);
      const label = url.hostname === "127.0.0.1" ? "local" : url.hostname;
      c.text(
        x + 3 + draft.method.length,
        ry,
        truncate(label, w - 10 - draft.method.length),
        { fg: t.text.muted }
      );
      c.text(x + w - 6, ry, String(status), {
        fg: status >= 400 ? t.status.error : t.text.muted,
      });

      const route = url.pathname === "/" ? url.host : url.pathname;
      c.text(x + 2, ry + 1, truncate(route, w - 5), { fg: t.text.secondary });
      ui.add({
        id,
        r,
        activate: () => this.reset(draft, params),
        hint: "Reuse " + draft.method + " " + url.host + url.pathname,
      });
    }
  }

  private result({ x, y, w, h }: Rect) {
    const { ui, response: r } = this,
      { frame: c, t } = ui;
    c.text(x + 1, y, "Response", { bold: true });
    ui.button(
      "clear-result",
      rect(x + w - 8, y, 8),
      "Clear",
      () => this.clearResponse(),
      r || this.failure ? "muted" : "disabled",
      "Clear the response"
    );
    if (!r) {
      const title = this.busy
        ? "Sending request…"
        : this.failure || this.notice || "Ready to send";
      const body = wrap(title, w - 4).slice(0, h - 3);
      const start = y + Math.max(1, Math.floor((h - body.length - 1) / 2));
      body.forEach((line, i) =>
        c.text(x + Math.floor((w - cells(line)) / 2), start + i, line, {
          fg: this.failure
            ? t.status.error
            : this.busy
              ? t.status.running
              : t.text.secondary,
          bold: true,
        })
      );
      if (!this.busy && !this.failure) {
        if (!this.draft.url)
          ui.button(
            "example",
            rect(x + Math.floor((w - 21) / 2), start + 2, 21),
            "Use example URL",
            () => {
              this.draft.url = "https://echo.hoppscotch.io";
              this.params = [];
              ui.select("url", this.draft.url.length);
            },
            "raised",
            "Fill in the Hoppscotch echo endpoint without sending"
          );
        else
          c.text(
            x + Math.floor((w - 29) / 2),
            start + 1,
            "Click Send to see a response.",
            { fg: t.text.muted }
          );
      }
      return;
    }
    const status = String(r.status) + " " + r.statusText;
    const size = r.truncated
      ? "128 KiB+"
      : r.bytes < 1024
        ? r.bytes + " B"
        : (r.bytes / 1024).toFixed(1) + " KiB";
    const meta = r.elapsed + " ms   " + size;
    const badge = truncate(status, Math.max(4, w - 24 - cells(meta)));
    c.text(x + 12, y, badge, {
      fg:
        r.status >= 400
          ? t.status.error
          : r.status >= 300
            ? t.status.warning
            : t.status.success,
      bold: true,
    });
    c.text(x + 14 + cells(badge), y, meta, { fg: t.text.secondary });
    ui.tabs(
      "view",
      x,
      y + 1,
      ["Pretty", "Raw", "Headers"],
      this.responseTab,
      (i) => {
        this.responseTab = i;
        this.copied = false;
        ui.setOffset("response");
      }
    );
    const text =
      this.responseTab === 2
        ? r.headers.map((p) => p.key + ": " + p.value).join("\n")
        : this.responseTab
          ? r.body
          : r.pretty;
    ui.button(
      "copy",
      rect(x + w - 9, y + 1, 9),
      this.copied ? "Sent ✓" : "Copy",
      () => {
        this.copy?.(clean(text));
        this.copied = true;
      },
      this.copy && text ? "raised" : "disabled",
      this.copied
        ? "Clipboard request sent · requires OSC 52 support"
        : "Copy the displayed response to the terminal clipboard"
    );
    const width = w - 4;
    if (!this.cache || text !== this.cache.text || width !== this.cache.width) {
      const rows = wrap(text || "(empty)", width);
      if (this.responseTab !== 2 && r.truncated)
        rows.push("Preview truncated at 128 KiB");
      this.cache = { text, width, rows };
    }
    const rows = this.cache.rows;
    const first = ui.scroll("response", rect(x, y + 2, w, h - 2), rows.length);
    const count = first + 1 + " / " + rows.length;
    if (cells(count) <= w - 36)
      c.text(x + w - 11 - cells(count), y + 1, count, { fg: t.text.muted });
    for (let i = 0; i < h - 2 && i + first < rows.length; i++) {
      const line = rows[first + i];
      const key =
        this.responseTab === 2
          ? line.match(/^[^:]+:/)?.[0]
          : this.responseTab === 0
            ? line.match(/^\s*"(?:[^"\\]|\\.)*"\s*:/)?.[0]
            : undefined;
      const ry = y + 2 + i;
      c.text(x + 1, ry, line, { fg: t.text.primary }, width);
      if (key) c.text(x + 1, ry, key, { fg: t.status.running }, width);
    }
  }
}
