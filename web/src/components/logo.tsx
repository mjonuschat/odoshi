/** The mark for small sizes in one colour: two gears that grip a strand. */
export function Logo() {
  return (
    <svg viewBox="0 0 64 64" aria-hidden className="size-7">
      <mask id="logo">
        <rect width="64" height="64" fill="white" />
        <path
          d="M-6 32H56"
          stroke="black"
          strokeWidth="6"
          strokeLinecap="round"
        />
        {[16.5, 47.5].map((y) => (
          <g key={y}>
            <circle
              cx="32"
              cy={y}
              r="12.5"
              fill="black"
              stroke="white"
              strokeWidth="5"
            />
            <circle cx="32" cy={y} r="3.2" fill="white" />
          </g>
        ))}
      </mask>
      <rect width="64" height="64" fill="currentColor" mask="url(#logo)" />
    </svg>
  )
}
