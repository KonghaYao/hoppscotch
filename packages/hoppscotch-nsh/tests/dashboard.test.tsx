import { expect, open, test } from "nsh/test"
import { theme } from "./fixtures"

const labels = ["Total Users", "Total Workspaces", "Total Requests", "Total Collections"]
const model = {
  title: "Dashboard",
  empty: "No metrics found",
  labels,
  icons: labels.map(() => '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1 1"/>'),
  counts: [17, 0, 432, 56],
  wide: true,
  state: "ready",
}

function dashboard(wide: boolean) {
  return open("../App.tsx", {
    width: wide ? 1068 : 320,
    height: wide ? 516 : 948,
    platform: "web",
    host: {
      params: {
        region: "dashboard",
        admin: true,
        initial: { model: { ...model, wide }, theme },
      },
      handlers: { action: true },
    },
  })
}

test("Dashboard replaces stale counts during refresh, failure and recovery", async () => {
  const app = await dashboard(true)
  expect(app.shows("0")).toBe(true)
  expect(app.shows("432")).toBe(true)
  expect(app.layout(labels[0])!.y).toBe(app.layout(labels[1])!.y)
  expect(app.layout(labels[0])!.x).toBeLessThan(app.layout(labels[1])!.x)
  await app.host.send("update", { model: { ...model, state: "loading", counts: [] }, theme })
  expect(app.shows("432")).toBe(false)
  expect(app.shows(model.empty)).toBe(false)
  await app.host.send("update", { model: { ...model, state: "empty", counts: [] }, theme })
  expect(app.shows(model.empty)).toBe(true)
  await app.host.send("update", { model: { ...model, counts: [18, 2, 435, 58] }, theme })
  expect(app.shows("435")).toBe(true)
  expect(app.shows(model.empty)).toBe(false)
})

test("Dashboard keeps all four metrics visible in one column on phones", async () => {
  const app = await dashboard(false)
  let lastY = 0
  for (const label of labels) {
    const card = app.layout(label)!
    expect(card.clipped).toBe(false)
    expect(card.y).toBeGreaterThan(lastY)
    expect(card.y + card.height).toBeLessThan(948)
    lastY = card.y
  }
})
