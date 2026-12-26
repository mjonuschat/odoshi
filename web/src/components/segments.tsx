import { cn } from "@/lib/utils"

/** Five segments, of which `lit` are on. */
export function Segments({ lit, label }: { lit: number; label: string }) {
  return (
    <div role="img" aria-label={label} className="grid grid-cols-5 gap-1.5">
      {[0, 1, 2, 3, 4].map((segment) => (
        <span
          key={segment}
          className={cn(
            "h-12 transition-colors duration-200",
            segment < lit ? "bg-primary" : "bg-off"
          )}
        />
      ))}
    </div>
  )
}
