import { expect, test } from "bun:test"

import { draftOf, formOf } from "./settings"

const settings = {
  host: "mainsail.local",
  port: 7125,
  has_key: true,
  spool: "after" as const,
  length: 750,
  cold_release: 0,
  heated_only: true,
  link: "connected",
}

// src/settings.rs reads these same two forms in a test.
test("the form says everything that is set", () => {
  expect(formOf(draftOf(settings)).toString()).toBe(
    "host=mainsail.local&port=7125&key=&spool=after&length=750&cold_release=never&heated_only=1"
  )
})

test("what does not apply is left out", () => {
  const draft = draftOf(settings)
  const form = formOf({
    ...draft,
    spool: "once",
    release: true,
    heatedOnly: false,
    removeKey: true,
  })
  expect(form.toString()).toBe(
    "host=mainsail.local&port=7125&key=&spool=once&length=&cold_release=10&heated_only=0&remove_key=1"
  )
})
