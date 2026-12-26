import {
  Check,
  ChevronRight,
  Eye,
  EyeOff,
  Lock,
  type LucideIcon,
  Pencil,
  RefreshCw,
  Wifi,
  WifiHigh,
  WifiLow,
} from "lucide-react"
import {
  type FormEvent,
  type ReactNode,
  useCallback,
  useEffect,
  useState,
} from "react"

import { Header, Icon } from "@/components/header"
import { Button } from "@/components/ui/button"
import { Input } from "@/components/ui/input"
import { Label } from "@/components/ui/label"
import { type Network, join, networks } from "@/lib/wifi"
import { cn } from "@/lib/utils"

type Step =
  | { at: "picking" }
  | { at: "typing"; name: string; locked: boolean; error?: string }
  | { at: "connecting"; name: string }
  | { at: "connected"; address: string }

/** Wi-Fi setup, in the feeder's own Wi-Fi. */
export function WifiPage() {
  const [step, setStep] = useState<Step>({ at: "picking" })

  async function connect(name: string, password: string, locked: boolean) {
    setStep({ at: "connecting", name })
    const outcome = await join(name, password)
    setStep(
      "address" in outcome
        ? { at: "connected", address: outcome.address }
        : { at: "typing", name, locked, error: outcome.error }
    )
  }

  return (
    <div className="mx-auto max-w-xl px-5 pb-16">
      <title>Wi-Fi setup</title>
      <Header links={false} />
      <main className="pt-10">
        {step.at === "picking" && (
          <Pick
            onPick={(name, locked) => setStep({ at: "typing", name, locked })}
          />
        )}
        {step.at === "typing" && (
          <Join
            {...step}
            onConnect={connect}
            onBack={() => setStep({ at: "picking" })}
          />
        )}
        {step.at === "connecting" && (
          <>
            <Title>Connecting</Title>
            <p className="mt-4 text-lg wrap-anywhere">to {step.name}</p>
            <p className="mt-6 text-muted-foreground">
              Your phone may lose the feeder's Wi-Fi now. The feeder's screen
              shows how it went.
            </p>
          </>
        )}
        {step.at === "connected" && (
          <>
            <Check
              aria-hidden
              strokeWidth={1.75}
              className="mb-5 size-10 text-ring"
            />
            <Title>Connected</Title>
            <p className="mt-4 text-lg">
              Go back to your own Wi-Fi and open this address to see the feeder
            </p>
            <p className="mt-8 border-y py-4 text-xl font-medium tabular-nums select-all">
              http://{step.address}
            </p>
            <p className="mt-4 text-sm text-muted-foreground">
              The feeder's screen shows it, too
            </p>
          </>
        )}
      </main>
    </div>
  )
}

function Title({ children }: { children: ReactNode }) {
  return (
    <h1 className="font-title text-4xl leading-none whitespace-nowrap">
      {children}
    </h1>
  )
}

function Pick({ onPick }: { onPick: (name: string, locked: boolean) => void }) {
  const [found, setFound] = useState<Network[]>()
  const [searching, setSearching] = useState(true)

  const search = useCallback(
    (again: boolean) =>
      networks(again)
        .then(setFound)
        .catch(() => {})
        .finally(() => setSearching(false)),
    []
  )
  useEffect(() => {
    search(false)
  }, [search])

  return (
    <>
      <Title>Choose Wi-Fi</Title>
      <ul className="mt-10 border-t">
        {found?.map(({ name, locked, signal }) => (
          <Entry
            key={name}
            icon={signal > -60 ? Wifi : signal > -75 ? WifiHigh : WifiLow}
            name={name}
            detail={locked ? <Icon of={Lock} /> : "Open"}
            onClick={() => onPick(name, locked)}
          />
        ))}
        <Entry
          icon={Pencil}
          name="Type a name"
          detail={<Icon of={ChevronRight} />}
          onClick={() => onPick("", true)}
        />
      </ul>
      {found?.length === 0 && (
        <p className="mt-4 text-muted-foreground">
          No networks found. The feeder can only use 2.4 GHz Wi-Fi.
        </p>
      )}
      <Button
        variant="outline"
        className="mt-8 w-full"
        disabled={searching}
        onClick={() => {
          setSearching(true)
          search(true)
        }}
      >
        <RefreshCw aria-hidden strokeWidth={1.5} className="size-[18px]" />
        {searching ? "Searching" : "Search again"}
      </Button>
    </>
  )
}

function Entry({
  icon,
  name,
  detail,
  onClick,
}: {
  icon: LucideIcon
  name: string
  detail: ReactNode
  onClick: () => void
}) {
  return (
    <li className="border-b">
      <button
        type="button"
        onClick={onClick}
        className="flex min-h-14 w-full cursor-pointer items-center gap-3 py-3 text-left transition-colors hover:bg-muted"
      >
        <Icon of={icon} />
        <span className="flex-1 font-medium wrap-anywhere">{name}</span>
        <span className="text-sm text-muted-foreground">{detail}</span>
      </button>
    </li>
  )
}

function Join({
  name: picked,
  locked,
  error,
  onConnect,
  onBack,
}: {
  name: string
  locked: boolean
  error?: string
  onConnect: (name: string, password: string, locked: boolean) => void
  onBack: () => void
}) {
  const [name, setName] = useState(picked)
  const [password, setPassword] = useState("")
  const [visible, setVisible] = useState(false)

  function submit(event: FormEvent) {
    event.preventDefault()
    onConnect(name, password, locked)
  }

  return (
    <form onSubmit={submit}>
      <Title>Connect</Title>
      <div className="mt-10 grid gap-6">
        <div className="grid gap-2">
          <Label htmlFor="name">Name</Label>
          <Input
            id="name"
            required
            autoFocus={!picked}
            autoComplete="off"
            autoCapitalize="none"
            spellCheck={false}
            value={name}
            onChange={(event) => setName(event.target.value)}
          />
        </div>
        {locked && (
          <div className="grid gap-2">
            <Label htmlFor="password">Password</Label>
            <div className="relative">
              <Input
                id="password"
                type={visible ? "text" : "password"}
                autoFocus={!!picked}
                autoComplete="off"
                autoCapitalize="none"
                spellCheck={false}
                className="pr-12"
                aria-invalid={!!error}
                aria-describedby={error ? "error" : undefined}
                value={password}
                onChange={(event) => setPassword(event.target.value)}
              />
              <button
                type="button"
                aria-label={visible ? "Hide password" : "Show password"}
                onClick={() => setVisible(!visible)}
                className="absolute inset-y-0 right-0 grid w-12 cursor-pointer place-items-center text-muted-foreground hover:text-foreground"
              >
                <Icon of={visible ? EyeOff : Eye} />
              </button>
            </div>
          </div>
        )}
      </div>
      <p
        id="error"
        role="alert"
        className={cn("text-destructive", error && "mt-3")}
      >
        {error}
      </p>
      <Button type="submit" className="mt-8 w-full">
        Connect
      </Button>
      <Button
        type="button"
        variant="outline"
        className="mt-3 w-full"
        onClick={onBack}
      >
        Other network
      </Button>
    </form>
  )
}
