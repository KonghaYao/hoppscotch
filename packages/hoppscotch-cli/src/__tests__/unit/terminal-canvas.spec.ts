import { afterEach, describe, expect, it, vi } from "vitest";
import {
  Canvas,
  cells,
  clean,
  graphemes,
  truncate,
  wrap,
} from "../../terminal/canvas";

describe("terminal columns", () => {
  it("counts grapheme clusters without widening common UI symbols", () => {
    const glyphs = ["e\u0301", "汉", "👩🏾‍💻", "🇨🇳", "1️⃣", "☑", "☑️"];
    expect(graphemes(glyphs.join(""))).toEqual(glyphs);
    expect(glyphs.map(cells)).toEqual([1, 2, 2, 2, 2, 1, 2]);
    expect(cells("│↔→△×…")).toBe(6);
    expect(cells("\u0301")).toBe(0);
    expect(cells("a\tb")).toBe(4);
  });

  it("clips with or without an ellipsis in cell units", () => {
    expect(truncate("A👩🏾‍💻中国", 4)).toBe("A👩🏾‍💻…");
    expect(truncate("A👩🏾‍💻中国", 4, "")).toBe("A👩🏾‍💻");
    expect(truncate("A👩🏾‍💻中国", 7)).toBe("A👩🏾‍💻中国");
    expect(truncate("abc", 0)).toBe("");
  });

  it("hard wraps multiline responses, including empty and very long lines", () => {
    expect(wrap("a界b\n\ne\u0301\tX\n", 3)).toEqual([
      "a界",
      "b",
      "",
      "e\u0301  ",
      "X",
      "",
    ]);
    expect(wrap("界", 1)).toEqual(["�"]);
    expect(wrap("x".repeat(128 * 1024), 64)).toHaveLength(2048);
  });

  it("removes terminal, bidi and malformed controls without dropping LF or tab", () => {
    const raw = "\x1b]52;c;xxxx\x07\x1b[31ma\x1b[0m\r\n\t\x9b2Jb\u202e\x1b";
    expect(clean(raw)).toBe("a\n\tb");
    expect(wrap(raw, 6)).toEqual(["a", "  b"]);
  });
});

describe("terminal canvas", () => {
  afterEach(() => {
    vi.unstubAllEnvs();
  });

  it("clips text and fills to the visible rectangle without wrapping", () => {
    const c = new Canvas(5, 3);
    c.fill(-1, -1, 4, 2, {}, "-");
    c.text(-2, 1, "abcdefg\nnot painted");
    c.text(2, 2, "a界", {}, 2);
    c.text(4, 2, "界");
    c.text(0, 3, "below");
    expect(c.plain()).toEqual(["---  ", "cdefg", "  a  "]);
  });

  it("repairs both halves of overwritten wide cells", () => {
    const c = new Canvas(6, 2);
    c.fill(0, 0, 6, 2, {}, "界");
    c.text(1, 0, "好");
    c.fill(1, 1, 4, 1, {}, ".");
    expect(c.plain()).toEqual([" 好 界", " .... "]);
    expect(c.plain().map(cells)).toEqual([6, 6]);
  });

  it("repairs styles without accepting control sequences through text or colors", () => {
    vi.stubEnv("NO_COLOR", "");
    const c = new Canvas(4, 1, { bg: "#010203" });
    c.fill(1, 0, 2, 1, { bg: "#1234ff" });
    c.text(0, 0, "\x1b[2JTest", { fg: "#FFFF00" });
    const out = c.render();
    expect(out).toContain("38;2;255;255;0;48;2;18;52;255mes");
    expect(out).toContain("48;2;1;2;3mt");
    expect(out).not.toContain("\x1b[2J");
    c.text(0, 0, "a", { fg: "#FFFFFF\x1b[9;9H" });
    expect(c.render()).not.toContain("\x1b[9;9H");
  });

  it("preserves text emphasis when NO_COLOR is set", () => {
    vi.stubEnv("NO_COLOR", "1");
    const c = new Canvas(1, 1, { bg: "#ffffff" });
    c.text(0, 0, "x", {
      fg: "#111111",
      bold: true,
      reverse: true,
      underline: true,
    });
    expect(c.render()).toContain("\x1b[0;1;4;7mx");
    expect(c.render()).not.toMatch(/(?:38|48);2;/);
  });

  it("only repaints changed rows and does not scroll at the bottom edge", () => {
    const prev = new Canvas(3, 2);
    const next = new Canvas(3, 2);
    expect(next.render(prev)).toBe("");
    next.text(2, 1, "x");
    const delta = next.render(prev);
    expect(delta).toContain("\x1b[?7l\x1b[2;1H");
    expect(delta).not.toContain("\x1b[1;1H");
    expect(delta).toContain("x\x1b[0m\x1b[?7h");
    expect(delta).not.toMatch(/[\r\n]/);
    expect(next.render(new Canvas(3, 1))).toContain("\x1b[1;1H");
    prev.text(2, 1, "x");
    expect(next.render(prev)).toBe("");
    next.text(2, 1, "x", { bold: true });
    expect(next.render(prev)).toContain("\x1b[2;1H");
  });
});
