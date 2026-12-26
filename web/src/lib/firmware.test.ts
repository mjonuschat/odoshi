import { expect, test } from "bun:test"

import { firmwareOf, isOlder } from "./firmware"

function image(name: string, version: string) {
  const bytes = new Uint8Array(112)
  bytes[0] = 0xe9
  new DataView(bytes.buffer).setUint32(32, 0xabcd5432, true)
  bytes.set(new TextEncoder().encode(version), 48)
  bytes.set(new TextEncoder().encode(name), 80)
  return bytes
}

test("a firmware file tells its name and version", () => {
  const found = firmwareOf(image("odoshi", "0.6.0").buffer)
  expect(found).toEqual({ name: "odoshi", version: "0.6.0" })
})

test("other files are no firmware", () => {
  const wrongStart = image("odoshi", "0.6.0")
  wrongStart[0] = 0
  const noDescription = image("odoshi", "0.6.0")
  noDescription[32] = 0
  for (const bytes of [wrongStart, noDescription, new Uint8Array(20)])
    expect(firmwareOf(bytes.buffer)).toBeUndefined()
})

test("versions compare by number", () => {
  expect(isOlder("0.5.9", "0.6.0")).toBe(true)
  expect(isOlder("0.9.0", "0.10.0")).toBe(true)
  expect(isOlder("0.10.0", "0.9.0")).toBe(false)
  expect(isOlder("0.6.0", "0.6.0")).toBe(false)
})
