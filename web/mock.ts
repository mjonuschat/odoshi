import type { Plugin } from "vite"

const sensors = (inlet: boolean, gear: boolean, buffer: number) => ({
  lines: [],
  inlet,
  gear,
  buffer,
})
const message = (...lines: string[]) => ({
  lines,
  inlet: null,
  gear: null,
  buffer: null,
})

const STATES: Record<string, object> = {
  empty: { state: "empty", title: "NO FILAMENT", ...sensors(false, false, 0) },
  ready: { state: "ready", title: "READY", ...sensors(true, true, 0) },
  loading: { state: "loading", title: "LOADING", ...sensors(true, true, 1) },
  feeding: { state: "automatic", title: "FEEDING", ...sensors(true, true, 4) },
  "no-printer": {
    state: "automatic",
    title: "FEEDING",
    ...sensors(true, true, 3),
  },
  unloading: {
    state: "unloading",
    title: "UNLOADING",
    ...sensors(true, true, 0),
  },
  stopped: {
    state: "ready",
    title: "STOPPED",
    ...message("Buffer not filling", "Check the spool"),
  },
  "spool-empty": {
    state: "end-held",
    title: "SPOOL EMPTY",
    ...message("Unload at printer", "then tap Retract"),
  },
  "no-power": {
    state: "empty",
    title: "NO 24 V",
    ...message("Motor has no power", "Check the 24 V plug"),
  },
}

/** For the dev server: a page opened with `?mock=feeding` gets that state instead of the feeder's. */
export function mock(): Plugin {
  return {
    name: "mock-feeder",
    configureServer(server) {
      server.middlewares.use((request, response, next) => {
        const page = new URL(request.headers.referer ?? "http://none")
        const name = page.searchParams.get("mock")
        const answers: Record<string, object | undefined> = {
          "/status": name ? STATES[name] : undefined,
          "/settings.json": name
            ? { link: name === "no-printer" ? "not reachable" : "connected" }
            : undefined,
        }
        const answer = answers[request.url ?? ""]
        if (name === "gone" && request.url === "/status") {
          response.statusCode = 503
          return response.end()
        }
        if (!answer) return next()
        response.setHeader("Content-Type", "application/json")
        response.end(JSON.stringify(answer))
      })
    },
  }
}
