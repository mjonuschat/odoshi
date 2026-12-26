import { afterEach, expect, mock, test } from "bun:test"

import { ask } from "./ask"

const real = globalThis.fetch
afterEach(() => {
  globalThis.fetch = real
})

/** Lets `fetch` fail with each of `errors` in turn, and then answer. */
function failing(...errors: Error[]) {
  const fake = mock(async () => {
    const error = errors.shift()
    if (error) throw error
    return new Response("fine")
  })
  globalThis.fetch = fake as unknown as typeof fetch
  return fake
}

const refused = () => new TypeError("Failed to fetch")

test("a refused connection is tried again", async () => {
  const fake = failing(refused(), refused())
  expect(await (await ask("/version")).text()).toBe("fine")
  expect(fake).toHaveBeenCalledTimes(3)
})

test("it gives up after three tries", async () => {
  const fake = failing(refused(), refused(), refused())
  await expect(ask("/version")).rejects.toThrow("Failed to fetch")
  expect(fake).toHaveBeenCalledTimes(3)
})

test("a feeder that takes too long is not asked again", async () => {
  const fake = failing(new DOMException("Too long", "TimeoutError"))
  await expect(ask("/version")).rejects.toThrow("Too long")
  expect(fake).toHaveBeenCalledTimes(1)
})
