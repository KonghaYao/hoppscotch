import { describe, expect, test, vi, afterEach } from "vitest";
import { Workbench } from "../../terminal/workbench";
import { cells } from "../../terminal/canvas";
import { UI, rect } from "../../terminal/widgets";
import { TerminalInput } from "../../terminal/input";
import type { InputEvent } from "../../terminal/input";

function harness(url = "", width = 110, height = 28) {
  const quit = vi.fn(),
    redraw = vi.fn(),
    copy = vi.fn();
  const app = new Workbench(url, redraw, quit, copy);
  let rows: string[] = [];
  const render = () => (rows = app.render(width, height).plain());
  const emit = (e: InputEvent) => {
    app.input(e);
    render();
  };
  const mouse = (
    x: number,
    y: number,
    action: "down" | "up" | "wheel" | "move",
    delta = 0
  ) => emit({ type: "mouse", x, y, action, button: 0, delta });
  function position(label: string, occurrence = 0) {
    for (let i = 0; i < rows.length; i++) {
      const j = rows[i].indexOf(label);
      if (j >= 0 && occurrence-- === 0)
        return { x: cells(rows[i].slice(0, j)), y: i };
    }
    throw new Error("Missing " + label + "\n" + rows.join("\n"));
  }
  const click = (label: string, n = 0) => {
    const { x, y } = position(label, n);
    mouse(x, y, "down");
    mouse(x, y, "up");
  };
  const text = (text: string, paste = false) =>
    emit({ type: "text", text, paste });
  const key = (key: string, ctrl = false) => emit({ type: "key", key, ctrl });
  render();
  return {
    app,
    quit,
    redraw,
    copy,
    render,
    position,
    click,
    text,
    key,
    mouse,
    emit,
  };
}
afterEach(() => vi.unstubAllGlobals());

describe("terminal workbench", () => {
  test.each([
    [56, 16],
    [80, 24],
    [120, 36],
    [151, 24],
  ])("uses the drawn targets at %ix%i", (w, h) => {
    const b = harness("", w, h);
    b.click("Use example URL");
    b.click("GET");
    b.click("PATCH");
    b.click("Headers");
    b.click("Name");
    b.text("X-Lang");
    b.click("Value", 1);
    b.text("zh-CN");
    b.click("Body");
    b.click("Request body");
    b.text('{\n  "text": "北京"\n}', true);
    b.click("Use JSON");
    expect(b.app.draft).toEqual({
      method: "PATCH",
      url: "https://echo.hoppscotch.io",
      headers: [
        { enabled: true, key: "X-Lang", value: "zh-CN" },
        { enabled: true, key: "Content-Type", value: "application/json" },
      ],
      body: '{\n  "text": "北京"\n}',
    });
    b.click("Light");
    expect(b.render()[0]).toContain("Dark");
    expect(b.render().map(cells)).toEqual(Array(h).fill(w));
    b.click("Quit");
    expect(b.quit).toHaveBeenCalledTimes(1);
  });

  test("editing the path retains disabled pairs, repeated keys and encoded newlines", () => {
    const b = harness("https://example.com/a?x=0&x=first%0Asecond#f");
    b.click("[✓]");
    expect(b.app.draft.url).toBe("https://example.com/a?x=first%0Asecond#f");
    b.click("a?");
    b.text("b");
    b.click("[ ]");
    expect(b.app.draft.url).toBe(
      "https://example.com/ba?x=0&x=first%0Asecond#f"
    );
    b.click("first↵second");
    b.text("X");
    expect(b.app.draft.url).toContain("x=Xfirst%0Asecond");
  });

  test("does not submit, type or quit when a focused row has scrolled out", () => {
    const fetch = vi.fn();
    vi.stubGlobal("fetch", fetch);
    const b = harness(
      "https://example.org/?one=1&two=2&three=3&four=4",
      56,
      16
    );
    const p = b.position("one", 1);
    b.click("one", 1);
    b.mouse(p.x, p.y, "wheel", 1);
    b.key("enter");
    b.text("q");
    expect(fetch).not.toHaveBeenCalled();
    expect(b.quit).not.toHaveBeenCalled();
    expect(b.app.draft.url).toContain("one=1");
  });

  test("captures the entire dropdown and does not click through to Send", () => {
    const fetch = vi.fn();
    vi.stubGlobal("fetch", fetch);
    const b = harness("https://example.com");
    b.click("GET");
    b.click("Send");
    expect(fetch).not.toHaveBeenCalled();
    b.click("GET");
    const input = new TerminalInput(b.emit);
    input.feed("\x1b\x1b[<35;22;5M");
    expect(b.render().join("\n")).not.toContain("DELETE");
    input.dispose();
  });

  test("positions the caret and replaces a drag selection by terminal columns", () => {
    const b = harness();
    b.click("Body");
    b.click("Request body");
    b.text("a北京b");
    const { x, y } = b.position("北京");
    b.mouse(x, y, "down");
    b.mouse(x + 4, y, "move");
    b.mouse(x + 4, y, "up");
    b.text("新");
    expect(b.app.draft.body).toBe("a新b");
    b.click("新");
    b.click("新");
    b.text("replaced", true);
    expect(b.app.draft.body).toBe("replaced");
  });

  test("restores the clicked request and switches the response between raw, headers and formatted", async () => {
    const fetch = vi
      .fn()
      .mockResolvedValue(
        new Response('{"yes":true}', { headers: { "X-Source": "worker" } })
      );
    vi.stubGlobal("fetch", fetch);
    const b = harness("https://example.org/users", 80, 24);
    b.click("Send");
    await vi.waitFor(() => expect(b.redraw).toHaveBeenCalled());
    expect(b.render().join("\n")).toContain('"yes": true');
    b.click("Raw");
    expect(b.render().join("\n")).toContain('{"yes":true}');
    expect(b.copy).not.toHaveBeenCalled();
    b.click("Copy");
    expect(b.copy).toHaveBeenCalledWith('{"yes":true}');
    b.click("Headers", 1);
    expect(b.render().join("\n")).toContain("x-source: worker");
    b.click("+ New");
    b.click("History");
    b.click("/users");
    expect(b.app.draft.url).toBe("https://example.org/users");
    expect(fetch).toHaveBeenCalledTimes(1);
  });

  test("keeps a stationary thumb offset when the pointer moves horizontally", () => {
    const ui = new UI();
    ui.begin(55, 12);
    ui.setOffset("body", 27);
    ui.scroll("body", rect(0, 0, 20, 5), 101);
    ui.dispatch({
      type: "mouse",
      action: "down",
      x: 19,
      y: 2,
      button: 0,
      delta: 0,
    });
    ui.dispatch({
      type: "mouse",
      action: "move",
      x: 18,
      y: 2,
      button: 0,
      delta: 0,
    });
    expect(ui.offset("body")).toBe(27);
  });
});
