import {
  ArrowDownToLine,
  ArrowRightToLine,
  Check,
  ChevronsRight,
  CircleDashed,
  CircleX,
  Cog,
  Columns4,
  Download,
  Hand,
  type LucideIcon,
  Minus,
  Pause,
  PlugZap,
  Printer,
  Settings2,
  Undo2,
  Unplug,
  X,
} from "lucide-react"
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
      <header className="flex h-16 items-center justify-between">
        <span className="font-title text-lg">odoshi</span>
        <nav className="flex gap-5 text-sm text-muted-foreground">
          <NavLink href="/settings" icon={Settings2}>
            Settings
          </NavLink>
          <NavLink href="/update" icon={Download}>
            Update
          </NavLink>
        </nav>
      </header>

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

            {status.buffer !== null && (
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
            )}

            <dl className="mt-10 border-t">
              {status.inlet !== null && (
                <Row
                  name="Inlet"
                  icon={ArrowDownToLine}
                  {...filament(status.inlet)}
                />
              )}
              {status.gear !== null && (
                <Row name="Gear" icon={Cog} {...filament(status.gear)} />
              )}
              {printer && (
                <Row
                  name="Printer"
                  icon={printer === "connected" ? Printer : Unplug}
                  mark={PRINTER_MARKS[printer] ?? "bad"}
                  value={printer}
                />
              )}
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

/** An empty sensor is no fault, so only a real problem gets the cross. */
type Mark = "good" | "none" | "bad"

const MARKS: Record<Mark, { icon: LucideIcon; color: string }> = {
  good: { icon: Check, color: "" },
  none: { icon: Minus, color: "text-muted-foreground" },
  bad: { icon: X, color: "text-destructive" },
}

/** Every other answer means that the printer cannot be followed. */
const PRINTER_MARKS: Record<string, Mark | undefined> = {
  connected: "good",
  connecting: "none",
  "not set up": "none",
}

const filament = (seen: boolean) =>
  seen
    ? { mark: "good" as const, value: "Loaded" }
    : { mark: "none" as const, value: "Empty" }

function Icon({ of: Shape }: { of: LucideIcon }) {
  return <Shape aria-hidden strokeWidth={1.5} className="size-[18px]" />
}

function NavLink({
  href,
  icon,
  children,
}: {
  href: string
  icon: LucideIcon
  children: ReactNode
}) {
  return (
    <a
      href={href}
      className="flex items-center gap-2 py-3 transition-colors hover:text-foreground"
    >
      <Icon of={icon} />
      {children}
    </a>
  )
}

function Row({
  name,
  icon,
  mark,
  value,
}: {
  name: string
  icon: LucideIcon
  mark: Mark
  value: string
}) {
  const { icon: MarkIcon, color } = MARKS[mark]
  return (
    <div className="flex h-14 items-center justify-between border-b">
      <dt className="flex items-center gap-2.5 text-muted-foreground">
        <Icon of={icon} />
        {name}
      </dt>
      <dd className={cn("flex items-center gap-2.5 font-medium", color)}>
        <span className="first-letter:uppercase">{value}</span>
        <MarkIcon aria-hidden strokeWidth={2.25} className="size-[18px]" />
      </dd>
    </div>
  )
}
