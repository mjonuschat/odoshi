import { expect, test } from "bun:test"

import { check, libraries } from "./libraries.ts"

const map = `
Archive member included to satisfy reference by file (symbol)

/out/libpp.a(wdev.o)          odoshi.o (wDev_Initialize)
/deps/libcompiler_builtins-0123456789abcdef.rlib(mem.o)
                              /out/libpp.a(wdev.o) (memcpy)
.iram0.text     0x40378400      0x10 /out/libphy.a(phy_init.o)
LOAD /toolchain/libunused.a
`

test("finds the libraries whose code is linked", () => {
  expect(libraries(map)).toEqual(["libcompiler_builtins", "libphy", "libpp"])
})

test("accepts the libraries that the notices cover", () => {
  expect(() => check(["libphy", "libpp"])).not.toThrow()
})

test("names a library that the notices do not cover", () => {
  expect(() => check(["libpp", "libc"])).toThrow(
    "The notices do not cover libc"
  )
})

test("refuses a map without libraries", () => {
  expect(() => check([])).toThrow("No libraries found in the link map")
})
