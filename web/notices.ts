/** Renders the license notices that the firmware serves and each release carries. */

/** Crates for which not even upstream has a license text. Pinned, so an update gets a new look. */
export const EXCEPTIONS = ["portable_atomic_enum@0.3.1", "void@1.0.2"]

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

  // Each text once, with all that it covers.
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
