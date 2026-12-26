import { ask } from "./ask"

export type Firmware = { name: string; version: string }

/** How much of a file `firmwareOf` needs. */
export const HEAD = 112

/** The name and version in the first bytes of a firmware file, or nothing if it is none. */
export function firmwareOf(bytes: ArrayBuffer): Firmware | undefined {
  const data = new DataView(bytes)
  if (
    data.byteLength < HEAD ||
    data.getUint8(0) !== 0xe9 ||
    data.getUint32(32, true) !== 0xabcd5432
  )
    return
  const text = (at: number) =>
    new TextDecoder().decode(bytes.slice(at, at + 32)).split("\0")[0]
  return { version: text(48), name: text(80) }
}

export function isOlder(version: string, than: string) {
  const [a, b] = [version, than].map((text) => text.split(".").map(Number))
  const at = a.findIndex((number, i) => number !== b[i])
  return at >= 0 && a[at] < b[at]
}

/** The version that the feeder runs, or `undefined` if other firmware answers. */
export async function installedVersion() {
  const answer = await ask("/version", undefined, 3000)
  return answer.ok ? answer.text() : undefined
}

/** Sends `file` and returns the feeder's answer, or `undefined` if there was none. */
export function send(file: File, onProgress: (part: number) => void) {
  // Not fetch, which does not report progress.
  return new Promise<{ ok: boolean; text: string } | undefined>((done) => {
    const request = new XMLHttpRequest()
    request.upload.onprogress = (event) =>
      onProgress(event.loaded / event.total)
    request.onload = () =>
      done({ ok: request.status === 200, text: request.responseText })
    request.onerror = () => done(undefined)
    request.open("POST", "/update")
    request.setRequestHeader("Content-Type", "application/octet-stream")
    request.send(file)
  })
}
