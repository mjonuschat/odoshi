import { Download, type LucideIcon, Settings2 } from "lucide-react"
import type { ReactNode } from "react"

import { Logo } from "@/components/logo"
import { cn } from "@/lib/utils"

/** Without `links` in the feeder's own Wi-Fi, which has none of the other pages. */
export function Header({ links = true }: { links?: boolean }) {
  return (
    <header className="flex h-16 items-center justify-between">
      <a href="/" className="flex items-center gap-2.5 py-2 font-title text-lg">
        <Logo />
        odoshi
      </a>
      {links && (
        <nav className="flex gap-5 text-sm">
          <NavLink href="/settings" icon={Settings2}>
            Settings
          </NavLink>
          <NavLink href="/update" icon={Download}>
            Update
          </NavLink>
        </nav>
      )}
    </header>
  )
}

export function Icon({ of: Shape }: { of: LucideIcon }) {
  return (
    <Shape aria-hidden strokeWidth={1.5} className="size-[18px] shrink-0" />
  )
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
  const here = location.pathname === href
  return (
    <a
      href={href}
      aria-current={here ? "page" : undefined}
      className={cn(
        "flex items-center gap-2 py-3 transition-colors hover:text-foreground",
        !here && "text-muted-foreground"
      )}
    >
      <Icon of={icon} />
      {children}
    </a>
  )
}
