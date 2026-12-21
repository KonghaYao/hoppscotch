// The NSH player is long lived. Routes, tab switches and mobile breakpoints
// move the same region between outlets without reinstalling window listeners.
export type Region = "navigation" | "dashboard" | "rest" | "graphql" | "query" | "realtime"
type Action = (action: string) => void
type Model = Record<string, unknown>
type Player = {
  loadSides?(names: string[], table: object): Promise<void>
  runModule(url: string, config: object): Promise<void>
  hostEvent(name: string, data: object): void
}
type Lease = { element: HTMLElement; model: Model; action: Action }
type Slot = {
  root: HTMLElement
  player?: Player
  current: Lease
  ready?: Promise<void>
}

const slots = new Map<Region, Slot>()
let observer: MutationObserver | undefined
let startup: ReturnType<typeof load> | undefined
async function load() {
  const metadata = document.getElementById("hopp-nsh")?.textContent
  if (!metadata) throw new Error("Missing packaged Hoppscotch NSH metadata")
  const { app, admin, base } = JSON.parse(metadata)
  const baseURL = new URL(base, document.baseURI).href
  const resolve = (file: string) => new URL(file, baseURL).href
  const wasm = fetch(resolve(app.wasm)).then(response => {
    if (!response.ok) throw new Error("NSH runtime HTTP " + response.status)
    return response
  })
  const [{ createPlayer }, bytes] = await Promise.all([import(/* @vite-ignore */ resolve(app.runtime)), wasm])
  // Use one download. Each player consumes its own Response.
  const buffer = await bytes.arrayBuffer()
  return { app, admin, baseURL, resolve, buffer, createPlayer }
}

function palette() {
  const css = getComputedStyle(document.documentElement)
  const color = (name: string) => css.getPropertyValue("--" + name + "-color").trim()
  return {
    primary: color("primary"), primaryLight: color("primary-light"), primaryDark: color("primary-dark"),
    secondary: color("secondary"), secondaryDark: color("secondary-dark"), divider: color("divider"),
    accent: color("accent"), accentDark: color("accent-dark"), accentContrast: color("accent-contrast"),
  }
}

function snapshot(slot: Slot) {
  // Vue proxies cannot cross the host boundary. Only the display model and
  // the theme are sent, never the store, auth tokens, body or request headers.
  return { model: JSON.parse(JSON.stringify(slot.current.model)), theme: palette() }
}

function update(slot: Slot) {
  if (slot.root.parentElement) slot.player?.hostEvent("update", snapshot(slot))
}

async function start(slot: Slot, region: Region) {
  // Take the first complete snapshot before any await. A route can disappear
  // while the runtime is downloading and release its lease.
  const initial = snapshot(slot)
  const { app, admin, baseURL, resolve, buffer, createPlayer } = await (startup ??= load())
  const player: Player = await createPlayer(slot.root, {
    wasm: Promise.resolve(new Response(buffer, { headers: { "Content-Type": "application/wasm" } })),
    baseURL, assets: app.assets, data: app.data, sides: app.sides,
    history: false, embedded: true, overlays: "viewport", overlay: false,
    host: {
      call(name: string, value: unknown) {
        if (name !== "action" || typeof value !== "string") throw new Error("Invalid NSH action")
        if (slot.root.isConnected) slot.current.action(value)
      },
    },
  })
  await player.loadSides?.(app.entrySides, app.sides)
  await player.runModule(resolve(app.code), {
    capabilities: app.capabilities, appId: app.id, chunks: app.chunks,
    nativeExports: app.nativeExports, linked: app.linked,
    params: { region, admin, initial },
  })
  slot.player = player
  // State can change while the module and its WASM runtime load.
  update(slot)
}

export function mountRegion(region: Region, lease: Lease) {
  let slot = slots.get(region)
  if (!slot) {
    const root = document.createElement("div")
    root.style.cssText = "width:100%;height:100%"
    slot = { root, current: lease }
    slots.set(region, slot)
  }
  slot.current = lease
  lease.element.append(slot.root)
  slot.ready ??= start(slot, region)
  if (!observer) {
    observer = new MutationObserver(() => slots.forEach(update))
    observer.observe(document.documentElement, {
      attributes: true, attributeFilter: ["class", "data-accent", "style"],
    })
  }
  update(slot)
  return {
    ready: slot.ready,
    set(model: Model) {
      lease.model = model
      if (slot.current === lease) update(slot)
    },
    release() {
      if (slot.current !== lease) return
      slot.root.remove()
      // Release component closures and reactive values even while detached.
      lease.action = () => {}
      lease.model = {}
      lease.element = slot.root
    },
  }
}
