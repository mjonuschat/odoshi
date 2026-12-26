import { resolve } from "node:path"
import tailwindcss from "@tailwindcss/vite"
import react from "@vitejs/plugin-react"
import { defineConfig } from "vite"
import { viteSingleFile } from "vite-plugin-singlefile"

const feeder = process.env.FEEDER ?? "http://192.0.2.1"

export default defineConfig({
  plugins: [react(), tailwindcss(), viteSingleFile()],
  resolve: { alias: { "@": resolve(import.meta.dirname, "./src") } },
  server: { proxy: { "/status": feeder, "/settings.json": feeder } },
  // One file with the fonts in it, because the feeder answers only two requests at a time.
  build: { assetsInlineLimit: () => true },
})
