import { expect, test } from "bun:test"

import { imported } from "./bundled.ts"

test("finds the packages that a stylesheet brings in", () => {
  const css = `
@import "tailwindcss";
@import 'tw-animate-css/dist/x.css';
@import url("@scope/styles/base.css");
@plugin "@tailwindcss/forms";
@import "./fonts.css";
@import "../other.css";
src: url("./fonts/a.woff2");
`
  expect(imported(css)).toEqual([
    "tailwindcss",
    "tw-animate-css",
    "@scope/styles",
    "@tailwindcss/forms",
  ])
})
