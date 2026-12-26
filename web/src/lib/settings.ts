/** What `/settings.json` answers. */
export type Settings = {
  host: string
  port: number
  has_key: boolean
  spool: "once" | "after"
  length: number
  /** Minutes, or 0 for never. */
  cold_release: number
  heated_only: boolean
  link: string
}

/** What is typed and chosen on the page. */
export type Draft = {
  host: string
  port: string
  key: string
  removeKey: boolean
  spool: Settings["spool"]
  length: string
  release: boolean
  minutes: string
  heatedOnly: boolean
}

export function draftOf(settings: Settings): Draft {
  return {
    host: settings.host,
    port: String(settings.port),
    key: "",
    removeKey: false,
    spool: settings.spool,
    length: settings.length ? String(settings.length) : "",
    release: settings.cold_release > 0,
    minutes: String(settings.cold_release || 10),
    heatedOnly: settings.heated_only,
  }
}

/** The form that `POST /settings` takes. */
export function formOf(draft: Draft): URLSearchParams {
  const form = new URLSearchParams({
    host: draft.host,
    port: draft.port,
    key: draft.key,
    spool: draft.spool,
    length: draft.spool === "after" ? draft.length : "",
    cold_release: draft.release ? draft.minutes : "never",
    heated_only: draft.heatedOnly ? "1" : "0",
  })
  if (draft.removeKey) form.set("remove_key", "1")
  return form
}
