import type { ReactNode } from "react"

import { Segments } from "@/components/segments"
import { type Status, useFeeder } from "@/lib/feeder"
import { cn } from "@/lib/utils"

const ABOUT: Record<Status["state"], string> = {
  empty: "Push filament into the inlet",
  parking: "Pulling the filament in",
  ready: "The motor is off. Tap Load to feed",
  loading: "On the way to the extruder",
  automatic: "Keeping the printer supplied",
  unloading: "Pulling the filament back",
  "end-held": "Holding the end of the filament",
}

/** The feeder writes titles in capitals for its small display. */
function sentence(title: string) {
  if (title === "NO 24 V") return "No 24 V"
  return title.charAt(0) + title.slice(1).toLowerCase()
}

export function StatusPage() {
  const { status, printer, gone } = useFeeder()
  const stopped = status?.title === "STOPPED" || status?.title === "NO 24 V"

  return (
    <div className="mx-auto max-w-xl px-5 pb-16">
      <header className="flex h-16 items-center justify-between">
        <span className="font-title text-lg">odoshi</span>
        <nav className="flex gap-5 text-sm text-muted-foreground">
          <a className="py-3 hover:text-foreground" href="/settings">
            Settings
          </a>
          <a className="py-3 hover:text-foreground" href="/update">
            Update
          </a>
        </nav>
      </header>

      <main className={cn("pt-10", gone && status && "opacity-40")}>
        {status && (
          <>
            <title>{sentence(status.title)}</title>
            <h1
              className={cn(
                "font-title text-[clamp(2.75rem,13vw,4.75rem)] leading-none",
                stopped && "text-destructive"
              )}
            >
              {sentence(status.title)}
            </h1>
            <p className="mt-4 min-h-14 text-lg text-muted-foreground">
              {status.lines.length
                ? status.lines.join(". ")
                : ABOUT[status.state]}
            </p>

            {status.buffer !== null && (
              <section className="mt-8">
                <Segments
                  lit={status.buffer}
                  label={`Buffer ${status.buffer} of 5`}
                />
                <p className="mt-3 flex justify-between text-sm text-muted-foreground">
                  <span>Buffer</span>
                  <span className="tabular-nums">{status.buffer} of 5</span>
                </p>
              </section>
            )}

            <dl className="mt-10 border-t">
              {status.inlet !== null && (
                <Row name="Inlet">{filament(status.inlet)}</Row>
              )}
              {status.gear !== null && (
                <Row name="Gear">{filament(status.gear)}</Row>
              )}
              <Row name="Printer">{printer}</Row>
            </dl>
          </>
        )}
      </main>

      <p role="status" className="mt-8 text-destructive">
        {gone && "The feeder does not answer. It may be switched off."}
      </p>
    </div>
  )
}

const filament = (seen: boolean) => (seen ? "Filament" : "Empty")

function Row({ name, children }: { name: string; children: ReactNode }) {
  return (
    <div className="flex h-14 items-center justify-between border-b">
      <dt className="text-muted-foreground">{name}</dt>
      <dd className="font-medium first-letter:uppercase">{children}</dd>
    </div>
  )
}
