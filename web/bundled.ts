/** Lists the packages in the built page, for the license notices. */
import { existsSync, readdirSync, readFileSync, writeFileSync } from "node:fs"
import { join } from "node:path"
import type { Plugin } from "vite"

import type { WebPackage } from "./notices.ts"

/**
 * The packages that a stylesheet imports. They are not among the modules, so they are read from the
 * CSS.
 */
export function imported(css: string): string[] {
  const imports = css.matchAll(/@(?:import|plugin)\s+(?:url\()?["']([^"']+)/g)
  return [...imports]
    .map((found) => found[1])
    .filter((path) => !/^([./]|@\/|https?:)/.test(path))
    .map((path) =>
      path
        .split("/")
        .slice(0, path.startsWith("@") ? 2 : 1)
        .join("/")
    )
}

function styles(): string[] {
  const source = join(import.meta.dirname, "src")
  return readdirSync(source, { recursive: true, encoding: "utf8" })
    .filter((file) => file.endsWith(".css"))
    .flatMap((file) => imported(readFileSync(join(source, file), "utf8")))
}

function describe(root: string): WebPackage {
  const manifest = JSON.parse(
    readFileSync(join(root, "package.json"), "utf8")
  ) as { name: string; version: string; license: string }
  const file = readdirSync(root).find((name) => /^licen[cs]e/i.test(name))
  return {
    name: manifest.name,
    version: manifest.version,
    license: manifest.license,
    text: file ? readFileSync(join(root, file), "utf8") : null,
  }
}

export function bundled(): Plugin {
  return {
    name: "bundled-packages",
    apply: "build",
    buildEnd() {
      const roots = new Set(
        styles().map((name) => join(import.meta.dirname, "node_modules", name))
      )
      for (const id of this.getModuleIds()) {
        const root = id.match(
          /^\0?(.*\/node_modules\/(?:@[^/]+\/)?[^/?]+)/
        )?.[1]
        if (root && existsSync(join(root, "package.json"))) roots.add(root)
      }
      const found = new Map(
        [...roots]
          .map(describe)
          .map((entry) => [`${entry.name}@${entry.version}`, entry])
      )
      const list = [...found.keys()].sort().map((key) => found.get(key)!)
      writeFileSync(
        join(import.meta.dirname, "bundled.json"),
        JSON.stringify(list, null, 2)
      )
    },
  }
}
