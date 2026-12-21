// Run the installed executable outside the checkout, without Node search
// paths, proxy settings, credentials or a package manager from the caller.
import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import { once } from "node:events";
import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { promisify } from "node:util";

assert(process.argv[2], "Usage: node probe.mjs /path/to/hopp [version]");
const hopp = resolve(process.argv[2]);
const pkg = new URL("../../packages/hoppscotch-cli/", import.meta.url);
const json = async (name) => JSON.parse(await readFile(new URL(name, pkg), "utf8"));
const version = process.argv[3] ?? (await json("package.json")).version;
const fixtures = "src/__tests__/e2e/fixtures/";
const mixed = await json(fixtures + "collections/mixed-rest-gql-coll.json");
const env = await json(fixtures + "environments/gql-envs.json");
const [legacy] = await json(fixtures + "collections/passes-coll.json");

const cwd = await mkdtemp(join(tmpdir(), "hopp release "));
const run = (args) => promisify(execFile)(hopp, args, {
  cwd,
  timeout: 45_000,
  env: { HOME: cwd, TMPDIR: cwd, PATH: "/usr/bin:/bin", NO_COLOR: "1" },
});

const seen = [];
const server = createServer((req, res) => {
  const method = req.method;
  const headers = Object.entries(req.headers).map(([key, value]) => ({ key, value }));
  seen.push([method, req.url, req.headers["x-hopp-greeting"]]);
  req.resume();
  res.setHeader("Content-Type", "application/json");
  res.end(JSON.stringify({ method, headers, data: { method, headers } }));
});

try {
  const result = await run(["--version"]);
  assert.equal(result.stdout.trim(), version);
  console.log("PASS installed hopp", version);

  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  const origin = "http://127.0.0.1:" + server.address().port;
  const [rest, gql] = mixed[0].requests;
  rest.endpoint = origin + "/rest";
  gql.url = origin + "/graphql";
  mixed[0].folders[0].requests[0].url = origin + "/nested";
  await writeFile(join(cwd, "mixed.json"), JSON.stringify(mixed));
  await writeFile(join(cwd, "env.json"), JSON.stringify(env));
  await run(["test", "mixed.json", "--env", "env.json", "--reporter-junit", "mixed.xml"]);
  const report = await readFile(join(cwd, "mixed.xml"), "utf8");
  for (const test of ["REST responds 200", "env templated header echoed", "anonymous query in nested folder"]) {
    assert(report.includes(test), "Missing assertion in JUnit: " + test);
  }
  assert.doesNotMatch(report, /<(?:failure|error|system-err)\b/);
  assert.deepEqual(seen.splice(0).sort(), [
    ["GET", "/rest", undefined],
    ["POST", "/graphql", "hello-world"],
    ["POST", "/nested", undefined],
  ]);
  console.log("PASS mixed REST and GraphQL, environment interpolation and JUnit");

  // This fixture sets HEADERS_TYPE1 in a pre-request script. The legacy
  // sandbox loads the platform-specific isolated-vm native module.
  const request = legacy.requests[0];
  request.endpoint = origin + "/<<HEADERS_TYPE1>>";
  legacy.requests = [request];
  for (const fail of [false, true]) {
    if (fail) {
      request.testScript = 'pw.test("expected failure", () => pw.expect(pw.response.status).toBe(404))';
    }
    await writeFile(join(cwd, "legacy.json"), JSON.stringify(legacy));
    const xml = fail ? "failure.xml" : "pass.xml";
    const execute = () => run(["test", "legacy.json", "--legacy-sandbox", "--reporter-junit", xml]);
    if (fail) await assert.rejects(execute, { code: 1 });
    else await execute();
    assert.deepEqual(seen.splice(0), [["GET", "/devblin_local1", undefined]]);
    const junit = await readFile(join(cwd, xml), "utf8");
    if (fail) {
      assert.match(junit, /name="expected failure/);
      assert.match(junit, /<failure type="AssertionFailure"/);
    } else {
      assert.match(junit, /name="Status code is 200/);
      assert.doesNotMatch(junit, /<(?:failure|error|system-err)\b/);
    }
  }
  console.log("PASS isolated-vm pre-request, successful assertions and exit 1 on assertion failure");
} finally {
  server.close();
  server.closeAllConnections();
  await rm(cwd, { recursive: true, force: true });
}
