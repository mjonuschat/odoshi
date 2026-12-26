import type { Plugin } from "vite"

const sensors = (inlet: boolean, gear: boolean, buffer: number) => ({
  lines: [],
  inlet,
  gear,
  buffer,
  print: null as string | null,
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
    ...sensors(true, true, 1),
    lines: ["Buffer not filling", "Check the spool"],
    print: "paused",
  },
  "not-paused": {
    state: "ready",
    title: "STOPPED",
    ...sensors(true, true, 0),
    lines: ["Buffer not filling", "Check the spool"],
    print: "not paused",
  },
  "spool-empty": {
    state: "end-held",
    title: "SPOOL EMPTY",
    ...sensors(false, false, 2),
    lines: ["Unload at printer", "then tap Retract"],
  },
  "no-power": {
    state: "empty",
    title: "NO 24 V",
    ...sensors(false, false, 0),
    lines: ["Motor has no power", "Check the 24 V plug"],
  },
}

const SETTINGS = {
  host: "mainsail.local",
  port: 7125,
  has_key: true,
  spool: "after",
  length: 200,
  cold_release: 10,
  heated_only: false,
}

const NETWORKS = [
  { name: "Workshop", locked: true, signal: -48 },
  { name: "Home 2.4 GHz", locked: true, signal: -67 },
  { name: "Guests", locked: false, signal: -82 },
]

/** How the last try in Wi-Fi setup goes. The password "wrongpassword" is refused. */
let attempt = { since: 0, password: "" }

function setup() {
  if (Date.now() - attempt.since < 2500) return { stage: "connecting" }
  return attempt.password === "wrongpassword"
    ? { stage: "failed", reason: "password" }
    : { stage: "connected", address: "192.168.1.42" }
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
            ? {
                ...SETTINGS,
                link: name === "no-printer" ? "not reachable" : "connected",
              }
            : undefined,
          "/networks": name ? { networks: NETWORKS } : undefined,
          "/setup": name ? setup() : undefined,
        }
        const answer = answers[request.url ?? ""]
        if (name === "gone" && request.url === "/status") {
          response.statusCode = 503
          return response.end()
        }
        if (name && request.url === "/version") return response.end("0.6.0")
        if (name && request.url === "/wifi" && request.method === "POST") {
          let body = ""
          request.on("data", (part) => (body += part))
          request.on("end", () => {
            const password = new URLSearchParams(body).get("password") ?? ""
            attempt = { since: Date.now(), password }
            const short = password.length > 0 && password.length < 8
            response.statusCode = short ? 400 : 200
            response.end()
          })
          return
        }
        if (name && request.method === "POST" && request.url !== "/networks") {
          request.resume()
          request.on("end", () => setTimeout(() => response.end(), 1000))
          return
        }
        if (!answer) return next()
        response.setHeader("Content-Type", "application/json")
        response.end(JSON.stringify(answer))
      })
    },
  }
}
