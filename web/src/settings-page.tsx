import { type FormEvent, type ReactNode, useEffect, useState } from "react"

import { Header } from "@/components/header"
import { PrinterRow } from "@/components/row"
import { Button } from "@/components/ui/button"
import { Input } from "@/components/ui/input"
import { Label } from "@/components/ui/label"
import { RadioGroup, RadioGroupItem } from "@/components/ui/radio-group"
import { Switch } from "@/components/ui/switch"
import { read, useFeeder } from "@/lib/feeder"
import { type Draft, type Settings, draftOf, formOf } from "@/lib/settings"
import { cn } from "@/lib/utils"

type Result = { text: string; bad?: boolean }

const REFUSED: Record<number, string> = {
  400: "Please check the fields",
  409: "The feeder is moving filament. Try again in a moment",
}

export function SettingsPage() {
  const { printer, gone } = useFeeder()
  const [hasKey, setHasKey] = useState(false)
  const [draft, setDraft] = useState<Draft>()
  const [result, setResult] = useState<Result>()

  async function load() {
    const settings = await read<Settings>("/settings.json")
    setHasKey(settings.has_key)
    setDraft(draftOf(settings))
  }

  useEffect(() => {
    let timer: ReturnType<typeof setTimeout>
    const tryLoad = () =>
      load().catch(() => {
        timer = setTimeout(tryLoad, 2000)
      })
    tryLoad()
    return () => clearTimeout(timer)
  }, [])

  function change(part: Partial<Draft>) {
    setResult(undefined)
    setDraft((now) => now && { ...now, ...part })
  }

  async function save(event: FormEvent) {
    event.preventDefault()
    if (!draft) return
    setResult({ text: "Saving" })
    try {
      const answer = await fetch("/settings", {
        method: "POST",
        body: formOf(draft),
        signal: AbortSignal.timeout(5000),
      })
      if (!answer.ok) {
        const text = REFUSED[answer.status] ?? "The feeder could not save this"
        return setResult({ text, bad: true })
      }
      await load()
      setResult({ text: "Saved" })
    } catch {
      setResult({ text: "The feeder does not answer", bad: true })
    }
  }

  return (
    <div className="mx-auto max-w-xl px-5 pb-16">
      <title>Settings</title>
      <Header />
      <main className="pt-10">
        <h1 className="font-title text-4xl leading-none">Settings</h1>
        {!draft && gone && (
          <p role="status" className="mt-8 text-destructive">
            The feeder does not answer. It may be switched off.
          </p>
        )}
        {draft && (
          <form onSubmit={save}>
            <Section title="Printer">
              {printer && (
                <dl className="border-t">
                  <PrinterRow link={printer} />
                </dl>
              )}
              <div className="grid grid-cols-[1fr_7rem] gap-4">
                <Field label="Host name or IP address" id="host">
                  <Input
                    id="host"
                    value={draft.host}
                    onChange={(e) => change({ host: e.target.value })}
                    autoComplete="off"
                    autoCapitalize="none"
                    spellCheck={false}
                    maxLength={64}
                    pattern="[A-Za-z0-9.\-]*"
                  />
                </Field>
                <Field label="Port" id="port">
                  <Input
                    id="port"
                    type="number"
                    min={1}
                    max={65535}
                    placeholder="7125"
                    value={draft.port}
                    onChange={(e) => change({ port: e.target.value })}
                  />
                </Field>
              </div>
              <Field
                label="API key"
                id="key"
                note="Only if your printer asks for one"
              >
                <Input
                  id="key"
                  type="password"
                  autoComplete="off"
                  maxLength={64}
                  pattern="[A-Za-z0-9]*"
                  placeholder={hasKey ? "Saved" : ""}
                  disabled={draft.removeKey}
                  value={draft.key}
                  onChange={(e) => change({ key: e.target.value })}
                />
              </Field>
              {hasKey && (
                <Toggle
                  id="remove-key"
                  label="Remove the saved key"
                  checked={draft.removeKey}
                  onChange={(removeKey) => change({ removeKey, key: "" })}
                />
              )}
            </Section>

            <Section title="When the spool runs out">
              <RadioGroup
                aria-label="When the spool runs out"
                value={draft.spool}
                onValueChange={(spool) =>
                  change({ spool: spool as Draft["spool"] })
                }
                className="gap-0"
              >
                <Choice value="once" label="Pause the print at once" />
                <Choice value="after" label="Pause after a length" />
              </RadioGroup>
              {draft.spool === "after" && (
                <Field
                  label="Length in mm"
                  id="length"
                  note="Must be shorter than your tube, or the print runs out of filament"
                >
                  <Input
                    id="length"
                    type="number"
                    min={1}
                    max={2000}
                    required
                    value={draft.length}
                    onChange={(e) => change({ length: e.target.value })}
                  />
                </Field>
              )}
            </Section>

            <Section title="Feeding">
              <Toggle
                id="release"
                label="Let go when the printer is idle and cold"
                note="Until then, the feeder keeps a grip on the filament"
                checked={draft.release}
                onChange={(release) => change({ release })}
              />
              {draft.release && (
                <Field label="After this many minutes" id="minutes">
                  <Input
                    id="minutes"
                    type="number"
                    min={1}
                    max={65535}
                    required
                    value={draft.minutes}
                    onChange={(e) => change({ minutes: e.target.value })}
                  />
                </Field>
              )}
              <Toggle
                id="heated-only"
                label="Refill only while the nozzle is heated"
                note="Leave this off if you load your extruder cold. Load always works"
                checked={draft.heatedOnly}
                onChange={(heatedOnly) => change({ heatedOnly })}
              />
            </Section>

            <Button type="submit" className="mt-12 w-full">
              Save
            </Button>
            <p
              role="status"
              className={cn("mt-4 min-h-6", result?.bad && "text-destructive")}
            >
              {result?.text}
            </p>
          </form>
        )}
      </main>
    </div>
  )
}

function Section({ title, children }: { title: string; children: ReactNode }) {
  return (
    <section className="mt-12">
      <h2 className="font-title text-lg">{title}</h2>
      <div className="mt-4 grid gap-6">{children}</div>
    </section>
  )
}

function Note({ children }: { children: ReactNode }) {
  return (
    <span className="text-sm leading-normal font-normal text-muted-foreground">
      {children}
    </span>
  )
}

function Field({
  label,
  id,
  note,
  children,
}: {
  label: string
  id: string
  note?: string
  children: ReactNode
}) {
  return (
    <div className="grid content-start gap-2">
      <Label htmlFor={id}>{label}</Label>
      {children}
      {note && <Note>{note}</Note>}
    </div>
  )
}

function Toggle({
  id,
  label,
  note,
  checked,
  onChange,
}: {
  id: string
  label: string
  note?: string
  checked: boolean
  onChange: (checked: boolean) => void
}) {
  return (
    <div className="flex items-start justify-between gap-6">
      <Label htmlFor={id} className="grid cursor-pointer gap-1">
        {label}
        {note && <Note>{note}</Note>}
      </Label>
      <Switch id={id} checked={checked} onCheckedChange={onChange} />
    </div>
  )
}

function Choice({ value, label }: { value: string; label: string }) {
  return (
    <Label className="h-14 cursor-pointer gap-3 border-b first:border-t">
      <RadioGroupItem value={value} />
      {label}
    </Label>
  )
}
