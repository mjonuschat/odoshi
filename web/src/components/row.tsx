import {
  Check,
  CirclePause,
  type LucideIcon,
  Minus,
  Printer,
  Unplug,
  X,
} from "lucide-react"

import { Icon } from "@/components/header"
import type { Status } from "@/lib/feeder"
import { cn } from "@/lib/utils"

/** An empty sensor is no fault, so only a real problem gets the cross. */
type Mark = "good" | "none" | "bad"

const MARKS: Record<Mark, { icon: LucideIcon; color: string }> = {
  good: { icon: Check, color: "" },
  none: { icon: Minus, color: "text-muted-foreground" },
  bad: { icon: X, color: "text-destructive" },
}

export function Row({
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

/** Every other answer means that the printer cannot be followed. */
const PRINTER_MARKS: Record<string, Mark | undefined> = {
  connected: "good",
  connecting: "none",
  "not set up": "none",
}

export function PrinterRow({ link }: { link: string }) {
  return (
    <Row
      name="Printer"
      icon={link === "connected" ? Printer : Unplug}
      mark={PRINTER_MARKS[link] ?? "bad"}
      value={link}
    />
  )
}

const PRINT_MARKS: Record<NonNullable<Status["print"]>, Mark> = {
  pausing: "none",
  paused: "good",
  "not paused": "bad",
}

export function PrintRow({ print }: { print: NonNullable<Status["print"]> }) {
  return (
    <Row
      name="Print"
      icon={CirclePause}
      mark={PRINT_MARKS[print]}
      value={print}
    />
  )
}
