/** The mark for small sizes: two gears that grip a strand. Same as web/logo/odoshi-mark-small.svg. */
export function Logo() {
  return (
    <svg viewBox="0 0 64 64" aria-hidden className="size-7">
      <rect width="64" height="64" fill="#FF6A2B" />
      <g stroke="#07080A">
        <path d="M-6 32H56" strokeWidth="6" strokeLinecap="round" />
        {[16.5, 47.5].map((y) => (
          <g key={y}>
            <circle cx="32" cy={y} r="12.5" fill="#F1F2F4" strokeWidth="5" />
            <circle cx="32" cy={y} r="3.2" fill="#07080A" stroke="none" />
          </g>
        ))}
      </g>
    </svg>
  )
}
