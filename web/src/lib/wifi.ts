import { ask } from "@/lib/ask"
import { read } from "@/lib/feeder"

export type Network = {
  name: string
  locked: boolean
  /** In dBm. */
  signal: number
}

/** What `/setup` answers. */
type Setup =
  | { stage: "closed" | "waiting" | "connecting" }
  | { stage: "connected"; address: string }
  | { stage: "failed"; reason: "password" | "missing" | "connection" }

export type Outcome = { address: string } | { error: string }

const REASONS = {
  password: "Wrong password",
  missing: "This network was not found",
  connection: "The connection did not work",
}

/** The networks in reach. With `again`, the feeder searches first. */
export async function networks(again: boolean): Promise<Network[]> {
  const answer = await ask(
    "/networks",
    { method: again ? "POST" : "GET" },
    15000
  )
  return (await answer.json()).networks
}

/** Tries a network and waits for how that ends. */
export async function join(name: string, password: string): Promise<Outcome> {
  try {
    const answer = await ask("/wifi", {
      method: "POST",
      body: new URLSearchParams({ name, password }),
    })
    if (!answer.ok)
      return {
        error:
          "Please check the name and the password. A password has at least 8 characters",
      }
  } catch {
    // The phone can lose the feeder's Wi-Fi here. The answer comes below if it returns.
  }
  for (;;) {
    await new Promise((done) => setTimeout(done, 1000))
    try {
      const setup = await read<Setup>("/setup")
      if (setup.stage === "connected") return { address: setup.address }
      if (setup.stage === "failed") return { error: REASONS[setup.reason] }
    } catch {
      // As above.
    }
  }
}
