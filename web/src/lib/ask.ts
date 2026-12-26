const TRIES = 3
const PAUSE = 300

/**
 * Asks the feeder, with a time limit for each try. The feeder takes few connections at a time and
 * refuses the next, so a refused one is tried again. Only for requests that may arrive twice.
 */
export async function ask(path: string, init?: RequestInit, limit = 5000) {
  for (let tries = 1; ; tries++) {
    try {
      return await fetch(path, { ...init, signal: AbortSignal.timeout(limit) })
    } catch (error) {
      // Fetch throws a TypeError if there was no connection.
      if (!(error instanceof TypeError) || tries === TRIES) throw error
      await new Promise((done) => setTimeout(done, PAUSE))
    }
  }
}
