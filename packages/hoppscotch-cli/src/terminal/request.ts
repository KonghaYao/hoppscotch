export const methods = [
  "GET",
  "POST",
  "PUT",
  "PATCH",
  "DELETE",
  "HEAD",
  "OPTIONS",
];

export type Pair = { enabled: boolean; key: string; value: string };

export type RequestDraft = {
  method: string;
  url: string;
  headers: Pair[];
  body: string;
};

export type Result = {
  status: number;
  statusText: string;
  elapsed: number;
  bytes: number;
  truncated: boolean;
  headers: Pair[];
  body: string;
  pretty: string;
};

const previewLimit = 128 * 1024;

// Keep partial URLs editable. Parsing the whole address with URL would also
// rewrite the path, origin, and fragment while the user edits a single cell.
function splitUrl(url: string) {
  const hash = url.indexOf("#");
  const base = hash < 0 ? url : url.slice(0, hash);
  const question = base.indexOf("?");
  return {
    path: question < 0 ? base : base.slice(0, question),
    query: question < 0 ? "" : base.slice(question + 1),
    fragment: url.slice(base.length),
  };
}

export function getParams(url: string): Pair[] {
  const rows: Pair[] = [];
  new URLSearchParams("?" + splitUrl(url).query).forEach((value, key) =>
    rows.push({ key, value, enabled: true })
  );
  return rows;
}

export function setParams(url: string, params: Pair[]): string {
  const { path, query, fragment } = splitUrl(url);
  // Retain spelling of unmodified pairs (e.g. flags, %20 vs +, escape case).
  const originals = new Map<string, string[]>();
  for (const part of query.split("&")) {
    if (!part) continue;
    const id = new URLSearchParams("?" + part).toString();
    const group = originals.get(id);
    if (group) group.push(part);
    else originals.set(id, [part]);
  }
  for (const group of originals.values()) group.reverse();

  const pairs: string[] = [];
  for (const { key, value, enabled } of params) {
    if (!enabled) continue;
    const id = new URLSearchParams([[key, value]]).toString();
    const original = originals.get(id)?.pop();
    if (original || key || value) pairs.push(original ?? id);
  }
  return path + (pairs.length ? "?" + pairs.join("&") : "") + fragment;
}

function requestHeaders(rows: Pair[]) {
  const headers = new Headers();
  rows.forEach(({ key, value, enabled }, i) => {
    if (!enabled || (!key && !value)) return;
    try {
      if (/[\r\n]/.test(value)) throw new Error();
      headers.append(key, value);
    } catch {
      // Values may contain credentials. Never echo them in validation errors.
      throw new Error(
        `Invalid header in row ${i + 1}. Check the name and value.`
      );
    }
  });
  return headers;
}

async function preview(response: Response) {
  const reader = response.body?.getReader();
  let body = "";
  let bytes = 0;
  if (!reader) return { body, bytes, truncated: false };

  const decoder = new TextDecoder();
  for (;;) {
    const { done, value } = await reader.read();
    if (done) return { body: body + decoder.decode(), bytes, truncated: false };
    const chunk = value.subarray(0, previewLimit - bytes);
    body += decoder.decode(chunk, { stream: true });
    bytes += chunk.byteLength;
    if (chunk.byteLength < value.byteLength) {
      await reader.cancel();
      // Don't flush a partial UTF-8 character at the cut-off.
      return { body, bytes, truncated: true };
    }
  }
}

function prettyJson(text: string): string {
  if (!/^\s*[[{]/.test(text)) return text;
  try {
    JSON.parse(text);
    // Format the original tokens so large integers, escapes and duplicate
    // keys survive. Limit expansion on deeply nested or very large documents.
    let depth = 0;
    let added = 0;
    function indent() {
      added += depth * 2 + 1;
      if (added > 2 * previewLimit) throw new RangeError();
      return "\n" + "  ".repeat(depth);
    }
    return text.replace(
      /"(?:\\.|[^"\\])*"|\s+|\[\s*\]|\{\s*\}|[{}[\],:]/g,
      (token) => {
        switch (token) {
          case "[":
          case "{":
            depth++;
            return token + indent();
          case "]":
          case "}":
            depth--;
            return indent() + token;
          case ",":
            return "," + indent();
          case ":":
            return ": ";
          default:
            return token.startsWith('"') ? token : token.trim();
        }
      }
    );
  } catch {
    return text;
  }
}

export async function sendRequest(
  draft: RequestDraft,
  signal: AbortSignal
): Promise<Result> {
  signal.throwIfAborted();
  const method = draft.method.toUpperCase();
  if (!methods.includes(method)) throw new Error("Unsupported HTTP method");
  if (!URL.canParse(draft.url))
    throw new Error("Enter a valid HTTP or HTTPS URL");
  const url = new URL(draft.url);
  if (url.protocol !== "http:" && url.protocol !== "https:") {
    throw new Error("Use HTTP or HTTPS");
  }
  if (url.username || url.password) {
    throw new Error("Use an Authorization header instead of URL credentials");
  }
  const headers = requestHeaders(draft.headers);
  const timeout = AbortSignal.timeout(30_000);
  const start = performance.now();
  try {
    const response = await fetch(url, {
      method,
      headers,
      body:
        method === "GET" || method === "HEAD"
          ? undefined
          : draft.body || undefined,
      signal: AbortSignal.any([signal, timeout]),
      redirect: "manual",
    });
    const { body, bytes, truncated } = await preview(response);
    const elapsed = Math.round(performance.now() - start);
    const responseHeaders: Pair[] = [];
    response.headers.forEach((value, key) =>
      responseHeaders.push({ enabled: true, key, value })
    );
    return {
      status: response.status,
      statusText: response.statusText,
      elapsed,
      bytes,
      truncated,
      headers: responseHeaders,
      body,
      pretty: truncated ? body : prettyJson(body),
    };
  } catch (error) {
    signal.throwIfAborted();
    if (timeout.aborted) throw new Error("Request timed out after 30 seconds");
    if (error instanceof TypeError && error.cause instanceof Error) {
      throw new Error(`Request failed: ${error.cause.message}`);
    }
    throw error;
  }
}
