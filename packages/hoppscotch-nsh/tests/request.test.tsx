import { expect, open, test } from "nsh/test"
import { theme } from "./fixtures"

function request(region: string, model: object) {
  return open("../App.tsx", {
    width: region === "query" ? 210 : region === "rest" ? 80 : 128,
    height: 34,
    platform: "web",
    host: {
      params: { region, admin: false, initial: { theme, model } },
      handlers: { action: true },
    },
  })
}

test("REST follows in-flight state and forwards send/cancel exactly once", async () => {
  const model = { primary: "Send", alternate: "Cancel", pending: false }
  const app = await request("rest", model)
  await app.press("Send")
  await app.host.send("update", { theme, model: { ...model, pending: true } })
  expect(app.shows("Send")).toBe(false)
  await app.press("Cancel")
  await app.host.send("update", { theme, model: { ...model, primary: "发送" } })
  expect(app.shows("发送")).toBe(true)
  expect(app.host.posts()).toEqual([
    { name: "action", data: "send" },
    { name: "action", data: "cancel" },
  ])
})

test("GraphQL connection cannot be started again until the host responds", async () => {
  const model = { primary: "Connect", alternate: "Disconnect", connected: false }
  const app = await request("graphql", model)
  await app.press("Connect")
  await app.host.send("update", { theme, model: { ...model, pending: true } })
  await expect(app.press("Connect")).rejects.toMatchObject({ code: "ERR_NSH_TEST_DISABLED" })
  await app.host.send("update", { theme, model: { ...model, connected: true } })
  await app.press("Disconnect")
  expect(app.host.posts().map(post => post.data)).toEqual(["connect", "disconnect"])
})

test("Query toolbar runs the selected operation, saves and stops subscriptions", async () => {
  const icon = '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1 1"/>'
  const model = {
    kind: "query", primary: "Run", alternate: "Stop", operation: "GetUsers",
    save: "Save", modifier: "Ctrl", icons: { run: icon, save: icon, stop: icon },
  }
  const app = await request("query", model)
  await app.press("GetUsers")
  await app.press("Save")
  await app.host.send("update", { theme, model: { ...model, pending: true } })
  expect(app.shows("GetUsers")).toBe(false)
  await app.press("Stop")
  await app.host.send("update", { theme, model: { ...model, operation: "" } })
  expect(app.shows("Stop")).toBe(false)
  expect(app.shows("Save")).toBe(true)
  expect(app.host.posts().map(post => post.data)).toEqual(["run", "save", "stop"])
})
