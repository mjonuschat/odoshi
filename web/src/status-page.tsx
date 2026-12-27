import {
  ArrowDownToLine,
  ArrowRightToLine,
  ChevronsRight,
  CircleDashed,
  CircleX,
  Cog,
  Columns4,
  Hand,
  type LucideIcon,
  Pause,
  PlugZap,
  Undo2,
} from "lucide-react"

import { Header, Icon } from "@/components/header"
import { PrintRow, PrinterRow, Row } from "@/components/row"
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

const STATE_ICONS: Record<Status["state"], LucideIcon> = {
  empty: CircleDashed,
  parking: ArrowRightToLine,
  ready: Pause,
  loading: ArrowRightToLine,
  automatic: ChevronsRight,
  unloading: Undo2,
  "end-held": CircleDashed,
}

/** Messages that cover the state and have an icon of their own. */
const MESSAGE_ICONS: Record<string, LucideIcon> = {
  STOPPED: CircleX,
  "NO 24 V": PlugZap,
  HELD: Hand,
  "PULL IT OUT": Hand,
  "NOT READY": Hand,
  "SPOOL EMPTY": CircleDashed,
}

/** The feeder writes titles in capitals for its small display. */
function sentence(title: string) {
  if (title === "NO 24 V") return "No 24 V"
  return title.charAt(0) + title.slice(1).toLowerCase()
}

/** Joins the lines of the small display. One that goes on in lower case is the same sentence. */
function text(lines: string[]) {
  return lines.reduce(
    (all, line) => all + (/^[a-z]/.test(line) ? " " : ". ") + line
  )
}

export function StatusPage() {
  const { status, printer, gone } = useFeeder()
  const StateIcon =
    status && (MESSAGE_ICONS[status.title] ?? STATE_ICONS[status.state])
  const stopped = status?.title === "STOPPED" || status?.title === "NO 24 V"

  return (
    <div className="mx-auto max-w-xl px-5 pb-16">
      <Header />

      <main className={cn("pt-10", gone && status && "opacity-40")}>
        {status && StateIcon && (
          <>
            <title>{sentence(status.title)}</title>
            <StateIcon
              aria-hidden
              strokeWidth={1.75}
              className={cn(
                "mb-5 size-10",
                // These two are drawn further in than the others.
                (StateIcon === ChevronsRight || StateIcon === Pause) && "-ml-2",
                status.state === "automatic" && "text-ring",
                stopped && "text-destructive"
              )}
            />
            <h1
              className={cn(
                "font-title text-[clamp(2.75rem,13vw,4.75rem)] leading-none",
                stopped && "text-destructive"
              )}
            >
              {sentence(status.title)}
            </h1>
            <p className="mt-4 min-h-14 text-lg text-muted-foreground">
              {status.lines.length ? text(status.lines) : ABOUT[status.state]}
            </p>

            <section className="mt-8">
              <Segments
                lit={status.buffer}
                label={`Buffer ${status.buffer} of 5`}
              />
              <p className="mt-3 flex justify-between text-sm text-muted-foreground">
                <span className="flex items-center gap-2.5">
                  <Icon of={Columns4} />
                  Buffer
                </span>
                <span className="tabular-nums">{status.buffer} of 5</span>
              </p>
            </section>

            <dl className="mt-10 border-t">
              <Row
                name="Inlet"
                icon={ArrowDownToLine}
                {...filament(status.inlet)}
              />
              <Row name="Gear" icon={Cog} {...filament(status.gear)} />
              {printer && <PrinterRow link={printer} />}
              {status.print && <PrintRow print={status.print} />}
            </dl>
          </>
        )}
      </main>

      <p role="status" className="mt-8 text-destructive">
        {gone && "The feeder does not answer. It may be switched off."}
      </p>

      <footer className="mt-12 flex gap-5 border-t pt-2 text-sm text-muted-foreground">
        <a
          href="/licenses"
          className="py-3 transition-colors hover:text-foreground"
        >
          Licenses
        </a>
        <a
          href="https://github.com/mjonuschat/odoshi"
          className="py-3 transition-colors hover:text-foreground"
        >
          GitHub
        </a>
      </footer>
    </div>
  )
}

const filament = (seen: boolean) =>
  seen
    ? { mark: "good" as const, value: "Loaded" }
    : { mark: "none" as const, value: "Empty" }
