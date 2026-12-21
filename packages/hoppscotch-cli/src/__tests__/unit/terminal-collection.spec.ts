import { mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { dirname, join, relative } from "node:path";
import { afterEach, beforeEach, describe, expect, test } from "vitest";

import { listDirectory, runCollection } from "../../terminal/collection";

describe("terminal collection runner", () => {
  const original = process.argv[1];
  let dir: string;
  let collection: string;
  let controller: AbortController;

  beforeEach(async () => {
    controller = new AbortController();
    dir = await mkdtemp(join(tmpdir(), "hopp picker "));
    collection = join(dir, "a & b.json");
    await writeFile(collection, "[]");
    // Exercise the real OS pipes, argument boundaries and termination signals.
    process.argv[1] = join(dir, "runner.cjs");
  });

  afterEach(async () => {
    process.argv[1] = original;
    controller.abort();
    await rm(dir, { recursive: true, force: true });
  });

  test("lists parent, folders and supported JSON files in that order", async () => {
    await mkdir(join(dir, "work"));
    await mkdir(join(dir, ".hidden"));
    for (const name of ["z.json", "ignored.jsonc", ".secret.json", "a.txt"]) {
      await writeFile(join(dir, name), "[]");
    }
    expect(await listDirectory(relative(process.cwd(), dir))).toEqual([
      { name: "..", path: dirname(dir), directory: true },
      { name: "work", path: join(dir, "work"), directory: true },
      { name: "a & b.json", path: collection, directory: false },
      { name: "z.json", path: join(dir, "z.json"), directory: false },
    ]);
  });

  test("passes paths literally, drains UTF-8 streams and reports the exit code", async () => {
    const env = join(dir, "env file.json");
    await writeFile(env, "{}");
    await writeFile(
      process.argv[1],
      `if (!process.execArgv.includes("--no-node-snapshot") || !process.env.NO_COLOR) process.exit(1)
       const bytes = Buffer.from("响应")
       process.stdout.write(bytes.subarray(0, 1))
       setTimeout(() => {
         process.stdout.write(bytes.subarray(1))
         process.stderr.write(JSON.stringify(process.argv.slice(2)))
         process.exitCode = 7
       }, 10)`
    );
    let output = "";
    const code = await runCollection(
      { collection: relative(process.cwd(), collection), env },
      controller.signal,
      (text) => (output += text)
    );
    expect(code).toBe(7);
    expect(output).toContain("响应");
    expect(output).toContain(
      JSON.stringify(["test", collection, "--env", env])
    );
  });

  test("rejects URLs, directories, empty paths and missing environments", async () => {
    await mkdir(join(dir, "folder.json"));
    for (const input of [
      { collection: "   ", env: "" },
      { collection: "https://example.org/file.json", env: "" },
      { collection: join(dir, "folder.json"), env: "" },
      { collection, env: join(dir, "missing.json") },
    ]) {
      await expect(
        runCollection(input, controller.signal, () => {})
      ).rejects.toThrow();
    }
  });

  test("cancels an active run and waits for its process to stop", async () => {
    await writeFile(
      process.argv[1],
      `if (process.argv.length !== 4) process.exit(1)
       process.stdout.write(String(process.pid))
       setTimeout(() => process.exit(9), 3000)`
    );
    const input = { collection, env: " " };
    let pid = 0;
    const running = runCollection(input, controller.signal, (text) => {
      pid = Number(text);
      controller.abort();
    });
    await expect(running).rejects.toMatchObject({ name: "AbortError" });
    expect(pid).toBeGreaterThan(0);
    expect(() => process.kill(pid, 0)).toThrow();
    await expect(
      runCollection(input, controller.signal, () => {})
    ).rejects.toMatchObject({
      name: "AbortError",
    });
  });
});
