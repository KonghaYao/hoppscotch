import { expect, open, test } from "nsh/test"
import { theme } from "./fixtures"

const paths = ["/", "/graphql", "/realtime", "/settings"]
const main = {
  active: "/",
  expanded: true,
  paths,
  hrefs: paths,
  icons: paths.map(() => '<svg viewBox="0 0 16 16"><circle cx="8" cy="8" r="4"/></svg>'),
  labels: ["REST", "GraphQL", "Realtime", "Settings"],
}

function navigation(
  model: object,
  width: number,
  height: number,
  region = "navigation",
  admin = false
) {
  return open("../App.tsx", {
    width, height, platform: "web",
    host: {
      params: { region, admin, initial: { model, theme } },
      handlers: { action: true },
    },
  })
}

test("Sidebar updates labels and collapsed links without reloading", async () => {
  const app = await navigation(main, 80, 320)
  expect(app.layout("REST")!.y).toBeLessThan(app.layout("GraphQL")!.y)
  await app.press("GraphQL")
  const model = {
    ...main,
    active: "/graphql",
    labels: ["REST", "GraphQL", "实时", "设置"],
  }
  await app.host.send("update", { model, theme })
  expect(app.shows("Settings")).toBe(false)
  await app.press("实时")
  await app.host.send("update", {
    model: { ...model, expanded: false, active: "/realtime/sse" }, theme,
  })
  await app.press("设置")
  expect(app.host.posts().map(post => post.data)).toEqual(["/graphql", "/realtime", "/settings"])
})

test("Mobile uses a single row with all four destinations", async () => {
  const app = await navigation({ ...main, mobile: true }, 320, 68)
  const first = app.layout("REST")!
  const last = app.layout("Settings")!
  expect(first.x).toBeLessThan(last.x)
  expect(first.y).toBe(last.y)
  expect(last.clipped).toBe(false)
  for (const label of main.labels) await app.press(label)
  expect(app.host.posts().map(post => post.data)).toEqual(paths)
})

test("Realtime forwards each protocol link to its own route", async () => {
  const routes = ["/realtime/websocket", "/realtime/sse", "/realtime/socketio", "/realtime/mqtt"]
  const labels = ["WebSocket", "SSE", "Socket.IO", "MQTT"]
  const model = { labels, paths: routes, hrefs: routes, active: routes[0], icons: main.icons }
  const app = await navigation(model, 600, 36, "realtime")
  for (const label of labels) await app.press(label)
  expect(app.host.posts().map(post => post.data)).toEqual(routes)
})

test("Admin links and brand send internal paths even with a URL prefix", async () => {
  const routes = ["/dashboard", "/users", "/teams", "/settings"]
  const model = {
    ...main,
    paths: routes,
    hrefs: routes.map(path => "/admin" + path),
    active: "/users/123",
    labels: ["Dashboard", "Users", "Workspaces", "Settings"],
    brand: "Hoppscotch",
    logo: "data:image/svg+xml," + encodeURIComponent(main.icons[0]),
  }
  const app = await navigation(model, 224, 320, "navigation", true)
  for (const label of model.labels) await app.press(label)
  await app.press(model.brand)
  expect(app.host.posts().map(post => post.data)).toEqual([...routes, "/dashboard"])
})
