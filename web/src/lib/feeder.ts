import { useEffect, useState } from "react"

import { ask } from "@/lib/ask"

/** What `/status` answers. */
export type Status = {
  state:
    | "empty"
    | "parking"
    | "ready"
    | "loading"
    | "automatic"
    | "unloading"
    | "end-held"
  title: string
  lines: string[]
  inlet: boolean
  gear: boolean
  buffer: number
  /** How the print fares, if the feeder has let one down. */
  print: "pausing" | "paused" | "not paused" | null
}

export async function read<T>(path: string): Promise<T> {
  const answer = await ask(path)
  if (!answer.ok) throw new Error(`${path}: ${answer.status}`)
  return answer.json()
}

/** Reads the status and the printer link again and again. `gone` once the feeder stops answering. */
export function useFeeder() {
  const [status, setStatus] = useState<Status>()
  const [printer, setPrinter] = useState<string>()
  const [gone, setGone] = useState(false)

  useEffect(() => {
    let timer: ReturnType<typeof setTimeout>
    let stopped = false
    let misses = 0
    async function refresh() {
      try {
        const now = await read<Status>("/status")
        const { link } = await read<{ link: string }>("/settings.json")
        if (stopped) return
        setStatus(now)
        setPrinter(link)
        setGone(false)
        misses = 0
      } catch {
        // One lost answer says nothing.
        misses += 1
        if (!stopped && misses > 1) setGone(true)
      }
      if (!stopped) timer = setTimeout(refresh, 2000)
    }
    refresh()
    return () => {
      stopped = true
      clearTimeout(timer)
    }
  }, [])

  return { status, printer, gone }
}
