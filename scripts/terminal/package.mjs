// Package the CLI's locked production graph and a matching runtime.
import { execFileSync } from "node:child_process";
import {
  chmodSync, copyFileSync, mkdirSync, mkdtempSync,
  readFileSync, readdirSync, rmSync,
} from "node:fs";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("../../", import.meta.url));
const cli = join(root, "packages/hoppscotch-cli");
const platform = { linux: "linux", darwin: "macos" }[process.platform];
const cpu = { x64: "amd64", arm64: "arm64" }[process.arch];
if (!platform || !cpu) throw new Error("Expected Linux or macOS on x64 or arm64");
const out = resolve(process.argv[2] ?? "artifacts");
const work = mkdtempSync(join(tmpdir(), "hoppscotch-"));
const stage = join(work, "stage");
const lib = join(stage, "libexec");
const app = join(lib, "app");
const bin = join(stage, "bin");

try {
  mkdirSync(bin, { recursive: true });
  mkdirSync(lib);
  mkdirSync(out, { recursive: true });

  // pnpm 10 derives the deployment lock from the workspace lock. A hoisted
  // tree keeps the archive independent of links into the development store.
  execFileSync("pnpm", [
    "--config.inject-workspace-packages=true", "--config.node-linker=hoisted",
    "--filter", "@hoppscotch/cli", "deploy", "--prod", "--offline",
    "--ignore-scripts", app,
  ], { cwd: root, stdio: "inherit" });
  for (const entry of readdirSync(app)) {
    if (!["bin", "dist", "node_modules", "package.json"].includes(entry)) {
      rmSync(join(app, entry), { recursive: true });
    }
  }
  const modules = join(app, "node_modules");
  for (const file of readdirSync(modules)) {
    if (file.startsWith(".")) rmSync(join(modules, file), { recursive: true });
  }
  for (const file of readdirSync(join(app, "dist"))) {
    if (file.endsWith(".map")) rmSync(join(app, "dist", file));
  }

  // Use the workspace binding for this Node ABI, including node-gyp output
  // on platforms for which isolated-vm ships no matching prebuild.
  const req = createRequire(join(cli, "package.json"));
  const binding = req.resolve("isolated-vm");
  const native = createRequire(binding)("node-gyp-build").path(dirname(binding));
  const ivm = join(modules, "isolated-vm");
  for (const dir of ["prebuilds", "build"]) {
    rmSync(join(ivm, dir), { recursive: true, force: true });
  }
  mkdirSync(join(ivm, "build/Release"), { recursive: true });
  copyFileSync(native, join(ivm, "build/Release/isolated_vm.node"));

  copyFileSync(process.execPath, join(lib, "node"));
  chmodSync(join(lib, "node"), 0o755);
  const nodeLicense = process.env.NODE_LICENSE ?? resolve(dirname(process.execPath), "../LICENSE");
  if (!readFileSync(nodeLicense, "utf8").includes("Node.js")) {
    throw new Error("NODE_LICENSE must point to the matching Node.js distribution license");
  }
  copyFileSync(nodeLicense, join(lib, "NODE-LICENSE"));
  copyFileSync(join(root, "LICENSE"), join(stage, "LICENSE"));
  copyFileSync(join(cli, "README.md"), join(stage, "README.md"));
  mkdirSync(join(stage, "docs"));
  copyFileSync(join(cli, "docs/terminal.png"), join(stage, "docs/terminal.png"));
  for (const name of ["PERI-LICENSE", "PERI-NOTICE"]) {
    copyFileSync(join(cli, name), join(stage, name));
  }

  for (const name of ["hopp", "hopp-tui"]) {
    copyFileSync(join(root, "scripts/terminal/hopp"), join(bin, name));
    chmodSync(join(bin, name), 0o755);
  }
  const archive = join(out, `hoppscotch-${platform}-${cpu}.tar.gz`);
  execFileSync("tar", ["-czf", archive, "-C", stage, "bin", "libexec", "LICENSE", "README.md", "docs", "PERI-LICENSE", "PERI-NOTICE"], {
    env: { ...process.env, COPYFILE_DISABLE: "1" },
  });
  console.log(archive);
} finally {
  rmSync(work, { recursive: true, force: true });
}
