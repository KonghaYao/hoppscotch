import { host, mount, signal } from "nsh"
import { Navigation } from "./ui/Navigation"
import { Request } from "./ui/Request"
import { Dashboard } from "./ui/Dashboard"

type Region = "navigation" | "realtime" | "dashboard" | "rest" | "graphql" | "query"
type Theme = Record<
  "primary" | "primaryLight" | "primaryDark" | "secondary" | "secondaryDark"
  | "accent" | "accentContrast" | "accentDark" | "divider", string
>

function surface<P extends { model: unknown }>(
  initial: unknown,
  _component: (props: P) => unknown
) {
  const state = signal(initial as { model: P["model"]; theme: Theme })
  host.on<ReturnType<typeof state>>("update", data => state.set(data))
  return {
    get model() { return state().model },
    get theme() { return state().theme },
    act: (action: string) => host.post("action", action),
  }
}

const { region, admin, initial } = host.params as unknown as {
  region: Region
  admin: boolean
  initial: unknown
}

mount(() => {
  switch (region) {
    case "navigation":
    case "realtime": {
      const view = surface(initial, Navigation)
      return <Navigation admin={admin} realtime={region === "realtime"} model={view.model} theme={view.theme} act={view.act} />
    }
    case "dashboard": {
      const view = surface(initial, Dashboard)
      return <Dashboard model={view.model} theme={view.theme} act={view.act} />
    }
    case "rest":
    case "query":
    case "graphql": {
      const view = surface(initial, Request)
      return <Request graphql={region !== "rest"} model={view.model} theme={view.theme} act={view.act} />
    }
    default:
      throw new Error("Unknown Hoppscotch region")
  }
})
