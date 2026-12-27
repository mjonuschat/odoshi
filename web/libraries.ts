/**
 * Fails if the firmware links a library that the license notices do not cover. cargo-about sees only
 * crates, not the C libraries that they or the compiler bring. Run with the link map as argument.
 */
import { readFileSync } from "node:fs"

/**
 * The libraries that the notices cover: `notices/rust-std.txt` and `notices/esp-wifi-libs.txt`. Add
 * one only after its license text is in the notices.
 */
const COVERED = [
  "libcompiler_builtins",
  "libespnow",
  "libnet80211",
  "libphy",
  "libpp",
  "libprintf",
  "libregulatory",
  "libwpa_supplicant",
]

/** The libraries in a GNU ld map that have code in the image. */
export function libraries(map: string): string[] {
  const members = map.matchAll(/([^\s()/]+?)(?:-[0-9a-f]{16})?\.(?:a|rlib)\(/g)
  return [...new Set([...members].map((member) => member[1]))].sort()
}

export function check(found: string[]) {
  if (!found.length) throw new Error("No libraries found in the link map")
  const uncovered = found.filter((library) => !COVERED.includes(library))
  if (uncovered.length) {
    throw new Error(`The notices do not cover ${uncovered.join(", ")}`)
  }
}

if (import.meta.main) check(libraries(readFileSync(process.argv[2], "utf8")))
