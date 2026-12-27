import { resolve } from "node:path"
import tailwindcss from "@tailwindcss/vite"
import react from "@vitejs/plugin-react"
import { type ProxyOptions, defineConfig } from "vite"
import { viteSingleFile } from "vite-plugin-singlefile"

import { bundled } from "./bundled.ts"
import { mock } from "./mock.ts"

const feeder = process.env.FEEDER ?? "http://192.0.2.1"

// The page comes from here, and only what it sends goes to the feeder.
const posts: ProxyOptions = {
  target: feeder,
  bypass: (request) => (request.method === "GET" ? "/index.html" : undefined),
}

export default defineConfig({
  plugins: [react(), tailwindcss(), viteSingleFile(), bundled(), mock()],
  resolve: { alias: { "@": resolve(import.meta.dirname, "./src") } },
  server: {
    proxy: {
      "/status": feeder,
      "/settings.json": feeder,
      "/version": feeder,
      "/licenses": feeder,
      "/settings": posts,
      "/update": posts,
    },
  },
  // One file with the fonts in it, because the feeder answers only two requests at a time.
  build: { assetsInlineLimit: () => true },
})
