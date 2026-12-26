import { resolve } from "node:path"
import tailwindcss from "@tailwindcss/vite"
import react from "@vitejs/plugin-react"
import { defineConfig } from "vite"
import { viteSingleFile } from "vite-plugin-singlefile"

import { mock } from "./mock.ts"

const feeder = process.env.FEEDER ?? "http://192.0.2.1"

export default defineConfig({
  plugins: [react(), tailwindcss(), viteSingleFile(), mock()],
  resolve: { alias: { "@": resolve(import.meta.dirname, "./src") } },
  server: {
    proxy: {
      "/status": feeder,
      "/settings.json": feeder,
      "/update": feeder,
      "/version": feeder,
      "/settings": {
        target: feeder,
        // The page comes from here, and only saving goes to the feeder.
        bypass: (request) =>
          request.method === "GET" ? "/index.html" : undefined,
      },
    },
  },
  // One file with the fonts in it, because the feeder answers only two requests at a time.
  build: { assetsInlineLimit: () => true },
})
