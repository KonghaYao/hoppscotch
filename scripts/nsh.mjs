// NSH builds the UI for both sites. Vue, editor workers and PWA assets still
// need their web bundler. Never load app code from a CDN or a previous dist.
import { createHash } from "node:crypto"
import { execFileSync } from "node:child_process"
import {
  existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, renameSync,
  rmSync, writeFileSync, copyFileSync,
} from "node:fs"
import { createRequire } from "node:module"
import { dirname, join, resolve } from "node:path"
import { fileURLToPath } from "node:url"

const file = fileURLToPath(import.meta.url)
const root = resolve(dirname(file), "..")
const dir = join(root, "packages/hoppscotch-nsh")
const site = join(dir, ".nsh/site")
const version = "0.9.0"
const cli = (args) => execFileSync("nsh", args, { cwd: dir, stdio: "inherit" })
const entries = path => readdirSync(path, { recursive: true, withFileTypes: true })
  .filter(entry => entry.isFile()).map(entry => join(entry.parentPath, entry.name).slice(path.length+1)).sort()

function fingerprint() {
  const hash = createHash("sha256").update(version).update(readFileSync(file))
  for (const name of ["App.tsx", "nsh.json", ...entries(join(dir, "ui")).map(name => join("ui", name))]) {
    hash.update(name.replaceAll("\\", "/")).update(readFileSync(join(dir, name)))
  }
  return hash.digest("hex")
}

function build() {
  const key = fingerprint()
  const output = join(site, key)
  const manifest = join(output, "manifest.json")
  if (existsSync(manifest)) return
  if (process.env.HOPP_NSH_PREBUILT === "1") {
    throw new Error("Missing or stale NSH web package. Rebuild the NSH stage.")
  }
  const installed = execFileSync("nsh", ["--version"], { encoding: "utf8" }).trim()
  if (installed.split(" ")[1] !== version) throw new Error("Expected nsh " + version + ", got " + installed)
  mkdirSync(site, { recursive: true })
  const temp = mkdtempSync(join(site, ".build-"))
  try {
    cli(["package", "--target", "web", "-o", temp])
    const packaged = join(temp, "Hoppscotch")
    const html = readFileSync(join(packaged, "index.html"), "utf8")
    const descriptor = html.match(/<script type="application\/json" id="nsh-app">(.+?)<\/script>/s)
    if (!descriptor) throw new Error("Missing NSH app manifest")
    const app = JSON.parse(descriptor[1])
    for (const filename of [app.runtime, app.code, app.wasm]) {
      if (!filename || !existsSync(join(packaged, filename))) throw new Error("Incomplete NSH output")
    }
    // Use the embedding API. Do not ship the second HTML launcher, service
    // worker, or compressed sidecars which the host's bundler cannot rewrite.
    const payload = join(temp, "payload")
    for (const name of entries(packaged)) {
      if (/^nsh-(?:start|prefetch|page)\./.test(name) || /\.(?:html|webmanifest|gz|br)$/.test(name)) continue
      mkdirSync(dirname(join(payload, name)), { recursive: true })
      copyFileSync(join(packaged, name), join(payload, name))
    }
    writeFileSync(join(payload, "manifest.json"), JSON.stringify(app))
    // Parallel web/admin builds may finish together. Only publish complete trees.
    try { renameSync(payload, output) } catch (err) {
      if (!existsSync(manifest)) throw err
    }
  } finally {
    rmSync(temp, { recursive: true, force: true })
  }
}

function bundle(target, args) {
  build()
  const cwd = join(root, "packages", target === "admin" ? "hoppscotch-sh-admin" : "hoppscotch-selfhost-web")
  const require = createRequire(join(cwd, "package.json"))
  const vite = join(dirname(require.resolve("vite/package.json")), "bin/vite.js")
  const dev = args[0] === "--dev"
  execFileSync(process.execPath, ["--max-old-space-size=8192", vite,
    ...(dev ? args.slice(1) : ["build", ...args])], { cwd, stdio: "inherit" })
}

// Vite's host adapter also serves assets in development. Resolving a request
// only through the file map keeps arbitrary filesystem paths inaccessible.
export function nshHost(admin) {
  let base, assets, app
  const refresh = () => {
    build()
    const output = join(site, fingerprint())
    app = JSON.parse(readFileSync(join(output, "manifest.json"), "utf8"))
    assets = new Map(entries(output).filter(name => name !== "manifest.json")
      .map(name => ["nsh/" + name.replaceAll("\\", "/"), join(output, name)]))
  }
  return {
    name: "hoppscotch-nsh-host",
    configResolved(config) {
      base = config.base
      refresh()
    },
    configureServer(server) {
      server.watcher.add([join(dir, "ui"), join(dir, "App.tsx"), join(dir, "nsh.json")])
      server.watcher.on("change", path => {
        if (path.startsWith(join(dir, "ui")) || [join(dir, "App.tsx"), join(dir, "nsh.json")].includes(path)) {
          try { refresh(); server.ws.send({ type: "full-reload" }) }
          catch (err) { server.config.logger.error(String(err)) }
        }
      })
      server.middlewares.use((req, res, next) => {
        const path = req.url?.split("?")[0]
        const asset = path?.startsWith(base) && assets.get(path.slice(base.length))
        if (!asset) return next()
        const mime = asset.endsWith(".js") ? "text/javascript" : asset.endsWith(".wasm") ? "application/wasm" : "application/octet-stream"
        res.setHeader("Content-Type", mime)
        res.end(readFileSync(asset))
      })
    },
    generateBundle() {
      for (const [fileName, path] of assets) {
        this.emitFile({ type: "asset", fileName, source: readFileSync(path) })
      }
    },
    transformIndexHtml() {
      return [
        { tag: "script", attrs: { id: "hopp-nsh", type: "application/json" },
          children: JSON.stringify({ admin, base: base + "nsh/", app }).replaceAll("<", "\\u003c"), injectTo: "head-prepend" },
        { tag: "link", attrs: { rel: "modulepreload", href: base + "nsh/" + app.runtime.replace(/^\.\//, "") } },
        { tag: "link", attrs: { rel: "preload", as: "fetch", type: "application/wasm", crossorigin: "anonymous", href: base + "nsh/" + app.wasm } },
      ]
    },
  }
}

if (process.argv[1] && resolve(process.argv[1]) === file) {
  const [command, ...args] = process.argv.slice(2)
  switch (command) {
    case "check": cli(["check"]); break
    case "test": cli(["test", "tests"]); break
    case "verify":
      cli(["check"])
      cli(["test", "tests"])
      build()
      break
    case "build": build(); break
    case "web": case "admin": bundle(command, args); break
    default: throw new Error("Expected check, test, verify, build, web or admin")
  }
}
