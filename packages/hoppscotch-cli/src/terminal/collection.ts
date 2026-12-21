import { spawn } from "node:child_process";
import { readdir, stat } from "node:fs/promises";
import { constants, homedir } from "node:os";
import { dirname, join, resolve } from "node:path";

export type Entry = { name: string; path: string; directory: boolean };

function localPath(input: string) {
  if (!input.trim() || /^(?:[a-z][\w+.-]*:|\/\/)/i.test(input.trim())) {
    throw new Error("Choose a local path");
  }
  if (input === "~") return homedir();
  if (input.startsWith("~/")) return join(homedir(), input.slice(2));
  return resolve(input);
}

export async function listDirectory(cwd: string): Promise<Entry[]> {
  const folder = localPath(cwd);
  const entries: Entry[] = [];
  for (const file of await readdir(folder, { withFileTypes: true })) {
    if (file.name.startsWith(".")) continue;
    const path = join(folder, file.name);
    const item = file.isSymbolicLink()
      ? await stat(path).catch(() => null)
      : file;
    if (!item) continue;
    // Match readJsonFile in the CLI, which requires the lowercase .json suffix.
    if (item.isDirectory() || (item.isFile() && file.name.endsWith(".json"))) {
      entries.push({ name: file.name, path, directory: item.isDirectory() });
    }
  }
  entries.sort(
    (a, b) =>
      Number(b.directory) - Number(a.directory) || a.name.localeCompare(b.name)
  );
  const parent = dirname(folder);
  if (parent !== folder) {
    entries.unshift({ name: "..", path: parent, directory: true });
  }
  return entries;
}

async function jsonFile(input: string) {
  const path = localPath(input);
  if (!path.endsWith(".json") || !(await stat(path)).isFile()) {
    throw new Error("Choose a local .json file");
  }
  return path;
}

export async function runCollection(
  input: { collection: string; env: string },
  signal: AbortSignal,
  onOutput: (text: string) => void
): Promise<number> {
  signal.throwIfAborted();
  const args = [
    "--no-node-snapshot",
    process.argv[1],
    "test",
    await jsonFile(input.collection),
  ];
  if (input.env.trim()) args.push("--env", await jsonFile(input.env));
  signal.throwIfAborted();

  return new Promise<number>((resolve, reject) => {
    const env = { ...process.env };
    delete env.FORCE_COLOR;
    env.NO_COLOR = "1";
    // Keep the runner out of the TUI's process group. Cancellation can then
    // stop the entire run without signalling the terminal or its shell.
    const grouped = process.platform !== "win32";
    const child = spawn(process.execPath, args, {
      detached: grouped,
      env,
      stdio: ["ignore", "pipe", "pipe"],
    });
    let failure: unknown;
    let timeout: NodeJS.Timeout | undefined;
    function kill(kind: NodeJS.Signals) {
      if (!child.pid) return;
      try {
        if (grouped) process.kill(-child.pid, kind);
        else child.kill(kind);
      } catch (error) {
        if ((error as NodeJS.ErrnoException).code !== "ESRCH")
          failure ??= error;
      }
    }
    function stop() {
      if (timeout) return;
      timeout = setTimeout(() => kill("SIGKILL"), 1000);
      kill("SIGTERM");
    }
    function fail(error: unknown) {
      failure ??= error;
      stop();
    }
    signal.addEventListener("abort", stop, { once: true });
    child.once("error", fail);
    for (const stream of [child.stdout, child.stderr]) {
      stream.setEncoding("utf8");
      stream.on("error", fail);
      stream.on("data", (chunk: string) => {
        if (timeout) return;
        try {
          onOutput(chunk);
        } catch (error) {
          fail(error);
        }
      });
    }
    // 'close' includes draining both pipes and reaping the process.
    child.once("close", (code, killedBy) => {
      signal.removeEventListener("abort", stop);
      if (timeout) {
        clearTimeout(timeout);
        if (grouped) kill("SIGKILL");
      }
      if (signal.aborted) reject(signal.reason);
      else if (failure) reject(failure);
      else if (code !== null) resolve(code);
      else if (killedBy) resolve(128 + constants.signals[killedBy]);
      else
        reject(new Error("The collection runner closed without an exit code"));
    });
  });
}
