import { describe, expect, test } from "bun:test"

import { type About, render, type WebPackage } from "./notices.ts"

const APACHE = "Apache License\nStandard text"
const MIT =
  "MIT License\n\nCopyright (c) <year> <copyright holders>\n\nPermission is hereby granted"

type Crate = {
  name: string
  version?: string
  license?: string
  text?: string
  file?: boolean
  kind?: string
}

function about(...crates: Crate[]): About {
  return {
    licenses: crates.map((c) => ({
      id: c.license ?? "Apache-2.0",
      name: c.license ?? "Apache License 2.0",
      text: c.text ?? APACHE,
      source_path: c.file === false ? null : `/registry/${c.name}/LICENSE`,
      used_by: [{ crate: { name: c.name, version: c.version ?? "1.0.0" } }],
    })),
    crates: crates.map((c) => ({
      package: {
        name: c.name,
        version: c.version ?? "1.0.0",
        authors: ["Some Author <some@author.example>"],
        repository: `https://example.org/${c.name}`,
        manifest_path: `/registry/${c.name}/Cargo.toml`,
        targets: [{ kind: [c.kind ?? "lib"] }],
      },
    })),
  }
}

const react: WebPackage = {
  name: "react",
  version: "19.0.0",
  license: "MIT",
  text: "Copyright (c) Meta",
}

function notices(
  rust: About,
  web: WebPackage[] = [react],
  extra: Record<string, string> = {}
) {
  return render({
    own: "OWN LICENSE",
    rust,
    extra,
    std: "STD",
    web,
    font: "FONT LICENSE",
  })
}

const bare = { license: "MIT", text: MIT, file: false }

describe("notices", () => {
  test("has every part", () => {
    const text = notices(about({ name: "thing" }))
    for (const part of [
      "OWN LICENSE",
      "thing 1.0.0",
      "Standard text",
      "STD",
      "react 19.0.0",
      "Copyright (c) Meta",
      "FONT LICENSE",
    ])
      expect(text).toContain(part)
  })

  test("names a crate that has no license text", () => {
    expect(() => notices(about({ name: "thing", ...bare }))).toThrow(
      "No license text for thing 1.0.0"
    )
  })

  test("accepts the standard Apache text", () => {
    expect(notices(about({ name: "thing", file: false }))).toContain(APACHE)
  })

  test("accepts 0BSD without a text", () => {
    const rust = about({
      name: "thing",
      license: "0BSD",
      text: "Zero",
      file: false,
    })
    expect(notices(rust)).toContain("thing 1.0.0")
  })

  test("notes an excepted crate without inventing a copyright", () => {
    const text = notices(about({ name: "void", version: "1.0.2", ...bare }))
    expect(text).toContain("Upstream ships no license text.")
    expect(text).toContain("Some Author")
    expect(text).toContain("https://example.org/void")
    expect(text).toContain("Permission is hereby granted")
    expect(text).not.toContain("<year>")
  })

  test("refuses a new version of an excepted crate", () => {
    const rust = about({ name: "void", version: "1.0.3", ...bare })
    expect(() => notices(rust)).toThrow("No license text for void 1.0.3")
  })

  test("leaves out procedural macros and odoshi itself", () => {
    const text = notices(
      about(
        { name: "maker", kind: "proc-macro", ...bare },
        { name: "odoshi", text: "Canonical" }
      )
    )
    expect(text).not.toContain("maker")
    expect(text).not.toContain("odoshi 1.0.0")
    expect(text).not.toContain("Canonical")
  })

  test("includes a crate's NOTICE file", () => {
    const text = notices(about({ name: "thing" }), [react], {
      "thing@1.0.0": "THING NOTICE",
    })
    expect(text).toContain("THING NOTICE")
  })

  test("prints a shared text once", () => {
    const text = notices(about({ name: "one" }, { name: "two" }))
    expect(text).toContain("one 1.0.0")
    expect(text).toContain("two 1.0.0")
    expect(text.split("Standard text").length).toBe(2)
  })

  test("refuses Wi-Fi libraries that the notice was not checked against", () => {
    const rust = about({ name: "esp-wifi-sys-esp32s3", version: "0.5.0" })
    expect(() => notices(rust)).toThrow(
      "The Wi-Fi library notice is for esp-wifi-sys-esp32s3@0.4.0, found esp-wifi-sys-esp32s3@0.5.0"
    )
  })

  test("refuses a web license outside the list", () => {
    const bad = { ...react, name: "thing", license: "GPL-3.0" }
    expect(() => notices(about(), [react, bad])).toThrow(
      "License of thing 19.0.0 is not allowed: GPL-3.0"
    )
  })

  test("refuses a web package without a text", () => {
    const bad = { ...react, name: "thing", text: null }
    expect(() => notices(about(), [react, bad])).toThrow(
      "No license text for thing 19.0.0"
    )
  })

  test("refuses a list without react", () => {
    expect(() => notices(about(), [])).toThrow(
      "The web package list is incomplete"
    )
  })
})
