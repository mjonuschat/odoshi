import { CircleX, Clock, FileUp, Info, type LucideIcon } from "lucide-react"
import { useEffect, useState } from "react"

import { Header, Icon } from "@/components/header"
import { Segments } from "@/components/segments"
import { Button } from "@/components/ui/button"
import { type Status, useFeeder } from "@/lib/feeder"
import {
  type Firmware,
  HEAD,
  firmwareOf,
  installedVersion,
  isOlder,
  send,
} from "@/lib/firmware"
import { cn } from "@/lib/utils"

type Step =
  | { at: "choosing" }
  | { at: "sending"; part: number }
  | { at: "restarting" }
  | { at: "done" }
  | { at: "failed"; text: string }

/** Something to know before pressing Install, shown at the button. */
type Hint = { icon: LucideIcon; text: string; bad?: boolean }

type Chosen = { file: File; firmware?: Firmware }

const MOVING = "The feeder is moving filament. You can update when it is done"

/** Why an update has to wait. */
const IN_USE: Partial<Record<Status["state"], string>> = {
  automatic:
    "The feeder is supplying your printer. Update after the print, or tap Load on the feeder to stop feeding",
  parking: MOVING,
  loading: MOVING,
  unloading: MOVING,
}

const wait = (ms: number) => new Promise((done) => setTimeout(done, ms))

export function UpdatePage() {
  const { status } = useFeeder()
  const [installed, setInstalled] = useState<string>()
  const [chosen, setChosen] = useState<Chosen>()
  const [step, setStep] = useState<Step>({ at: "choosing" })

  useEffect(() => {
    let timer: ReturnType<typeof setTimeout>
    const load = () =>
      installedVersion()
        .then(setInstalled)
        .catch(() => {
          timer = setTimeout(load, 2000)
        })
    load()
    return () => clearTimeout(timer)
  }, [])

  const busy = step.at === "sending" || step.at === "restarting"
  // The feeder refuses an update then.
  const inUse = status && IN_USE[status.state]
  const hints: Hint[] = []
  if (chosen) hints.push(...remarks(chosen, installed))
  if (inUse) hints.push({ icon: Clock, text: inUse })

  async function choose(file?: File) {
    if (!file) return
    setStep({ at: "choosing" })
    const head = await file.slice(0, HEAD).arrayBuffer()
    setChosen({ file, firmware: firmwareOf(head) })
  }

  async function install(file: File) {
    setStep({ at: "sending", part: 0 })
    const answer = await send(file, (part) => setStep({ at: "sending", part }))
    if (!answer?.ok) {
      const text =
        answer?.text ||
        "The feeder did not answer. Reload this page to see which version it runs"
      return setStep({ at: "failed", text })
    }
    setStep({ at: "restarting" })
    await wait(4000)
    for (let tries = 0; tries < 20; tries++) {
      try {
        setInstalled((await installedVersion()) ?? "Other firmware")
        setChosen(undefined)
        return setStep({ at: "done" })
      } catch {
        await wait(2000)
      }
    }
    setStep({
      at: "failed",
      text: "The feeder does not answer yet. Its address may have changed, so look at its screen",
    })
  }

  return (
    <div className="mx-auto max-w-xl px-5 pb-16">
      <title>Update</title>
      <Header />
      <main className="pt-10">
        <h1 className="font-title text-4xl leading-none">Update</h1>
        <dl className="mt-10 border-t">
          <Version name="Installed" value={installed} />
          {chosen?.firmware && (
            <Version name="This file" value={label(chosen.firmware)} />
          )}
        </dl>

        {busy ? (
          <Progress step={step} />
        ) : (
          <>
            <label className="mt-8 flex min-h-24 cursor-pointer items-center gap-3 border border-dashed border-input px-5 transition-colors focus-within:outline-2 focus-within:outline-ring hover:bg-muted">
              <Icon of={FileUp} />
              <span className="min-w-0 truncate">
                {chosen?.file.name ?? "Choose a firmware file"}
              </span>
              <input
                type="file"
                accept=".bin"
                className="sr-only"
                onChange={(event) => choose(event.target.files?.[0])}
              />
            </label>
            <Button
              className="mt-8 w-full"
              aria-describedby={hints.length ? "hints" : undefined}
              disabled={!chosen?.firmware || !!inUse}
              onClick={() => chosen && install(chosen.file)}
            >
              Install
            </Button>
            {hints.length > 0 && (
              <ul
                id="hints"
                className="grid gap-3 border border-t-0 px-5 py-4 text-sm text-muted-foreground"
              >
                {hints.map(({ icon, text, bad }) => (
                  <li
                    key={text}
                    className={cn("flex gap-3", bad && "text-destructive")}
                  >
                    <Icon of={icon} />
                    <span className="flex-1">{text}</span>
                  </li>
                ))}
              </ul>
            )}
          </>
        )}

        <p
          role="status"
          className={cn(
            "mt-4 min-h-6",
            step.at === "failed" && "text-destructive"
          )}
        >
          {step.at === "done" && "The feeder is running again"}
          {step.at === "failed" && step.text}
        </p>
      </main>
    </div>
  )
}

const label = ({ name, version }: Firmware) =>
  name === "odoshi" ? version : `${name} ${version}`

function Version({ name, value }: { name: string; value?: string }) {
  return (
    <div className="flex h-14 items-center justify-between gap-6 border-b">
      <dt className="text-muted-foreground">{name}</dt>
      <dd className="truncate font-medium tabular-nums">{value}</dd>
    </div>
  )
}

/** What to know about the file before installing it. */
function remarks({ firmware }: Chosen, installed?: string): Hint[] {
  if (!firmware)
    return [{ icon: CircleX, text: "This is not a firmware file", bad: true }]
  if (firmware.name !== "odoshi")
    return [{ icon: Info, text: "This file replaces Odoshi" }]
  if (installed && isOlder(firmware.version, installed))
    return [
      { icon: Info, text: "This file is older than the installed version" },
    ]
  return []
}

function Progress({ step }: { step: Step }) {
  const part = step.at === "sending" ? step.part : 1
  const text =
    step.at === "restarting"
      ? "Installed. The feeder is restarting"
      : part < 1
        ? "Sending the file. Keep this page open"
        : "Checking the file"
  return (
    <section className="mt-8">
      <Segments lit={Math.floor(part * 5)} label="Progress" />
      <p
        role="status"
        className="mt-3 flex justify-between text-sm text-muted-foreground"
      >
        <span>{text}</span>
        {part < 1 && (
          <span className="tabular-nums">{Math.floor(part * 100)} %</span>
        )}
      </p>
    </section>
  )
}
