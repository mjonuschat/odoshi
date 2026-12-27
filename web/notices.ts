/** Renders the license notices that the firmware serves and each release carries. */

import { execFileSync } from "node:child_process"
import { mkdirSync, readdirSync, readFileSync, writeFileSync } from "node:fs"
import { dirname, join } from "node:path"
import { gzipSync } from "node:zlib"

/** Crates for which not even upstream has a license text. Pinned, so an update gets a new look. */
export const EXCEPTIONS = ["portable_atomic_enum@0.3.1", "void@1.0.2"]

/**
 * The version whose C libraries `notices/esp-wifi-libs.txt` was checked against. cargo-about sees
 * only the license of the crate, not of what is in its libraries.
 */
const WIFI_LIBRARIES = "esp-wifi-sys-esp32s3@0.4.0"

const WEB_LICENSES = [
  "MIT",
  "ISC",
  "Apache-2.0",
  "0BSD",
  "BSD-2-Clause",
  "BSD-3-Clause",
]

/** The standard text serves for these: Apache asks for its text, 0BSD for nothing. */
const NO_TEXT_NEEDED = ["Apache-2.0", "0BSD"]

/** The part of `cargo about generate --format json` that is used here. */
export type About = {
  licenses: {
    id: string
    name: string
    text: string
    source_path: string | null
    used_by: { crate: { name: string; version: string } }[]
  }[]
  crates: {
    package: {
      name: string
      version: string
      authors: string[]
      repository: string | null
      manifest_path: string
      targets: { kind: string[] }[]
    }
  }[]
}

export type WebPackage = {
  name: string
  version: string
  license: string
  text: string | null
}

export function render(input: {
  own: string
  rust: About
  /** `name@version` to the NOTICE and COPYRIGHT files of that crate. */
  extra: Record<string, string>
  std: string
  web: WebPackage[]
  font: string
}): string {
  const linked = new Map(
    input.rust.crates
      .map(({ package: crate }) => crate)
      .filter(
        (crate) =>
          crate.name !== "odoshi" &&
          !crate.targets.every((target) => target.kind.includes("proc-macro"))
      )
      .map((crate) => [`${crate.name}@${crate.version}`, crate])
  )

  for (const [id, crate] of linked) {
    if (crate.name.startsWith("esp-wifi-sys-") && id !== WIFI_LIBRARIES) {
      throw new Error(
        `The Wi-Fi library notice is for ${WIFI_LIBRARIES}, found ${id}`
      )
    }
  }

  const shared = new Map<string, Set<string>>()
  const add = (text: string, user: string) => {
    const key = text.trim()
    shared.set(key, (shared.get(key) ?? new Set()).add(user))
  }
  const excepted: string[] = []

  for (const license of input.rust.licenses) {
    for (const { crate: user } of license.used_by) {
      const id = `${user.name}@${user.version}`
      const crate = linked.get(id)
      if (!crate) continue
      const label = `${user.name} ${user.version}`
      if (license.source_path || NO_TEXT_NEEDED.includes(license.id)) {
        add(license.text, label)
      } else if (EXCEPTIONS.includes(id)) {
        excepted.push(
          [
            label,
            crate.repository ?? "",
            `Authors: ${crate.authors.join(", ")}`,
            "Upstream ships no license text.",
            "",
            license.text.replace(/^Copyright \(c\) <year>.*\n\n?/m, "").trim(),
          ].join("\n")
        )
      } else {
        throw new Error(`No license text for ${label}`)
      }
    }
  }

  for (const [id, text] of Object.entries(input.extra)) {
    const crate = linked.get(id)
    if (crate) add(text, `${crate.name} ${crate.version}`)
  }

  if (!input.web.some((found) => found.name === "react")) {
    throw new Error("The web package list is incomplete")
  }
  for (const found of input.web) {
    const label = `${found.name} ${found.version}`
    if (!WEB_LICENSES.includes(found.license)) {
      throw new Error(`License of ${label} is not allowed: ${found.license}`)
    }
    if (found.text === null) throw new Error(`No license text for ${label}`)
    add(found.text, label)
  }

  const rule = "-".repeat(72)
  return [
    input.own.trim(),
    input.std.trim(),
    ...[...shared].map(
      ([text, users]) => `Used by: ${[...users].join(", ")}\n\n${text}`
    ),
    ...excepted,
    `Archivo font, part of the web page\n\n${input.font.trim()}`,
  ]
    .join(`\n\n${rule}\n\n`)
    .concat("\n")
}

/** Writes the notices for the firmware and for a release. Run after the page is built. */
function main() {
  const web = import.meta.dirname
  const root = join(web, "..")
  const read = (...path: string[]) => readFileSync(join(root, ...path), "utf8")

  const rust = JSON.parse(
    execFileSync(
      "cargo",
      "about generate --locked --fail --features firmware --format json".split(
        " "
      ),
      {
        cwd: root,
        encoding: "utf8",
        maxBuffer: 1 << 28,
        stdio: ["ignore", "pipe", "inherit"],
      }
    )
  ) as About

  const extra: Record<string, string> = {}
  for (const { package: crate } of rust.crates) {
    const folder = dirname(crate.manifest_path)
    const files = readdirSync(folder, { withFileTypes: true })
      .filter((file) => file.isFile() && /^(notice|copyright)/i.test(file.name))
      .map((file) => readFileSync(join(folder, file.name), "utf8"))
    if (files.length) {
      extra[`${crate.name}@${crate.version}`] = files.join("\n\n")
    }
  }

  const text = render({
    own: [
      "odoshi and the licenses of what it contains",
      "odoshi is licensed under MIT or Apache-2.0, at your option.",
      read("LICENSE-MIT"),
      read("LICENSE-APACHE"),
    ].join("\n\n"),
    rust,
    extra,
    std: [
      read("notices", "rust-std.txt"),
      read("notices", "esp-wifi-libs.txt"),
    ].join("\n"),
    web: JSON.parse(read("web", "bundled.json")) as WebPackage[],
    font: read("web", "src", "fonts", "OFL.txt"),
  })

  mkdirSync(join(root, "target"), { recursive: true })
  writeFileSync(join(root, "target", "THIRD-PARTY-NOTICES.txt"), text)
  writeFileSync(
    join(root, "src", "pages", "notices.txt.gz"),
    gzipSync(text, { level: 9 })
  )
}

if (import.meta.main) main()
