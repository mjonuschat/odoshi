import { useEffect, useState } from "react"

/** What `/status` answers. The sensors are missing while a message covers them. */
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
  inlet: boolean | null
  gear: boolean | null
  buffer: number | null
}

async function read<T>(path: string): Promise<T> {
  const answer = await fetch(path, { signal: AbortSignal.timeout(5000) })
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
    async function refresh() {
      try {
        const now = await read<Status>("/status")
        const { link } = await read<{ link: string }>("/settings.json")
        if (stopped) return
        setStatus(now)
        setPrinter(link)
        setGone(false)
      } catch {
        if (!stopped) setGone(true)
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
