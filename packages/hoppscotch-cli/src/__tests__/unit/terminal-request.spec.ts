import { once } from "node:events";
import { createServer } from "node:http";
import { afterAll, beforeAll, describe, expect, test, vi } from "vitest";

import {
  getParams,
  setParams,
  sendRequest,
  type Pair,
  type RequestDraft,
} from "../../terminal/request";

const row = (key: string, value: string, enabled = true): Pair => ({
  key,
  value,
  enabled,
});

describe("Terminal query editor", () => {
  test("retains flags, duplicate names, escape spelling and the fragment", () => {
    const prefix = "https://EXAMPLE.test:443/a/../b";
    const query = "?flag&tag=one%20two&tag=one+two&=%2f&val=a%3Db";
    const url = prefix + query + "#fragment?not=a+parameter";
    const rows = getParams(url);
    expect(rows).toEqual([
      row("flag", ""),
      row("tag", "one two"),
      row("tag", "one two"),
      row("", "/"),
      row("val", "a=b"),
    ]);
    expect(setParams(url, rows)).toBe(url);
    rows[4].value = "a&b #c+d";
    expect(setParams(url, rows)).toBe(
      url.replace("val=a%3Db", "val=a%26b+%23c%2Bd")
    );
  });

  test("supports unfinished addresses, disabled and placeholder rows", () => {
    expect(getParams("partial#frag?foo=1")).toEqual([]);
    expect(setParams("partial#frag?foo=1", [row("x", "字")])).toBe(
      "partial?x=%E5%AD%97#frag?foo=1"
    );
    const url = "/path?unwanted=1#anchor";
    const rows = [row("unwanted", "1", false), row("", "")];
    expect(setParams(url, rows)).toBe("/path#anchor");
    expect(setParams(url, [...rows, row("", "v")])).toBe("/path?=v#anchor");
    expect(getParams("??a=1")).toEqual([row("?a", "1")]);
  });
});

const limit = 128 * 1024;
const server = createServer(async (req, res) => {
  switch (req.url) {
    case "/redirect":
      res.writeHead(307, { location: "/target" });
      res.end("Redirecting");
      return;
    case "/pending":
      res.write("not done");
      return;
    case "/limit":
      res.end("x".repeat(limit));
      return;
    case "/truncated":
      res.end("x".repeat(limit - 1) + "字");
      return;
    case "/json":
      res.end('{"id":9007199254740993,"message":"a, b: [ ]","items":[{}]}');
      return;
    case "/broken":
      res.end("{no JSON here");
      return;
    case "/nested":
      res.end("[".repeat(2000) + "]".repeat(2000));
      return;
    default: {
      let body = "";
      req.setEncoding("utf8");
      for await (const chunk of req) body += chunk;
      res.setHeader("set-cookie", ["one=1", "two=2"]);
      res.end(
        JSON.stringify({
          body,
          method: req.method,
          path: req.url,
          tag: req.headers["x-tag"],
        })
      );
    }
  }
});

let origin: string;
beforeAll(async () => {
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  const address = server.address();
  if (!address || typeof address === "string") throw new Error("No test port");
  origin = `http://127.0.0.1:${address.port}`;
});

afterAll(async () => {
  const closed = once(server, "close");
  server.close();
  server.closeAllConnections();
  await closed;
});

function send(
  path: string,
  changes: Partial<RequestDraft> = {},
  signal = new AbortController().signal
) {
  return sendRequest(
    { method: "GET", url: origin + path, headers: [], body: "", ...changes },
    signal
  );
}

describe("Terminal HTTP client", () => {
  test("sends UTF-8 bodies with all enabled header values and no fragment", async () => {
    const result = await send("/echo?a=1#local", {
      method: "POST",
      headers: [
        row("X-tag", "one"),
        row("X-tag", "skip", false),
        row("x-tag", "two"),
        row("invalid header", "skip", false),
        row("", ""),
      ],
      body: "你好",
    });
    expect(result.status).toBe(200);
    expect(result.elapsed).toBeGreaterThanOrEqual(0);
    expect(result.bytes).toBe(Buffer.byteLength(result.body));
    expect(result.headers.filter((h) => h.key === "set-cookie")).toEqual([
      row("set-cookie", "one=1"),
      row("set-cookie", "two=2"),
    ]);
    const echo = {
      body: "你好",
      method: "POST",
      path: "/echo?a=1",
      tag: "one, two",
    };
    expect(result.body).toBe(JSON.stringify(echo));
    expect(result.pretty).toBe(JSON.stringify(echo, null, 2));
  });

  test("suppresses GET and HEAD bodies and leaves redirects visible", async () => {
    expect(JSON.parse((await send("/", { body: "unused" })).body).body).toBe(
      ""
    );
    expect(await send("/", { method: "HEAD", body: "unused" })).toMatchObject({
      bytes: 0,
      body: "",
      truncated: false,
    });
    const redirect = await send("/redirect");
    expect(redirect.status).toBe(307);
    expect(redirect.headers).toContainEqual(row("location", "/target"));
  });

  test("distinguishes an exact cap from a truncated UTF-8 character", async () => {
    expect(await send("/limit")).toMatchObject({
      bytes: limit,
      truncated: false,
    });
    const result = await send("/truncated");
    expect(result.bytes).toBe(limit);
    expect(result.truncated).toBe(true);
    expect(result.body).toBe("x".repeat(limit - 1));
    expect(result.pretty).toBe(result.body);
  });

  test("formats JSON without rounding IDs and bounds pathological indentation", async () => {
    const result = await send("/json");
    expect(result.pretty).toContain('\n  "id": 9007199254740993,');
    expect(result.pretty).toContain('"message": "a, b: [ ]"');
    expect((await send("/broken")).pretty).toBe("{no JSON here");
    const nested = await send("/nested");
    expect(nested.pretty).toBe(nested.body);
  });

  test("rejects bad URLs and invalid header rows without echoing secrets", async () => {
    await expect(send("/", { url: "file:///tmp/example" })).rejects.toThrow(
      "Use HTTP or HTTPS"
    );
    await expect(send("/", { url: "unfinished" })).rejects.toThrow(
      "valid HTTP"
    );
    await expect(
      send("/", { url: "https://a:secret@example.test/" })
    ).rejects.toThrow("Authorization header");
    await expect(
      send("/", { headers: [row("X", "1"), row("X-Key", "secret\r\nfoo")] })
    ).rejects.toThrow(/^Invalid header in row 2\. Check the name and value\.$/);
  });

  test("cancels a pending request after the server receives it", async () => {
    const controller = new AbortController();
    const incoming = once(server, "request");
    const result = send("/pending", {}, controller.signal);
    await incoming;
    controller.abort();
    await expect(result).rejects.toMatchObject({ name: "AbortError" });
  });

  test("reports the request timeout separately from user cancellation", async () => {
    const timeout = vi
      .spyOn(AbortSignal, "timeout")
      .mockReturnValue(AbortSignal.abort());
    try {
      await expect(send("/")).rejects.toThrow("timed out after 30 seconds");
      expect(timeout).toHaveBeenCalledWith(30_000);
    } finally {
      timeout.mockRestore();
    }
  });
});
