import type { ReactNode } from 'react'

/** Skull and how often a player died; nothing at 0. */
export function DeathCount({ n }: { n: number }) {
  if (n === 0) return null
  return (
    <span
      className="tabular inline-flex shrink-0 items-center gap-0.5 text-xs font-semibold text-red-400"
      title={n === 1 ? 'Died once' : `Died ${n} times`}
    >
      <svg viewBox="0 0 16 16" className="h-3 w-3" fill="currentColor" fillRule="evenodd">
        <path d="M8 1a6 6 0 0 0-6 6c0 2 .9 3.5 2.5 4.4V14a1 1 0 0 0 1 1h5a1 1 0 0 0 1-1v-2.6C13.1 10.5 14 9 14 7a6 6 0 0 0-6-6ZM5.7 6a1.5 1.5 0 1 1 0 3 1.5 1.5 0 0 1 0-3Zm4.6 0a1.5 1.5 0 1 1 0 3 1.5 1.5 0 0 1 0-3Z" />
      </svg>
      {n}
    </span>
  )
}

export function Card({ title, children, right }: { title?: string; children: ReactNode; right?: ReactNode }) {
  return (
    <section className="rounded-lg border border-white/5 bg-white/3 p-4">
      {(title || right) && (
        <div className="mb-3 flex items-center justify-between">
          {title && <h2 className="text-xs font-semibold tracking-wide text-zinc-400 uppercase">{title}</h2>}
          {right}
        </div>
      )}
      {children}
    </section>
  )
}

export function Stat({ label, value, sub, accent }: { label: string; value: string; sub?: string; accent?: string }) {
  return (
    <div className="rounded-lg border border-white/5 bg-white/3 px-4 py-3">
      <div className="text-xs text-zinc-400">{label}</div>
      <div className={`tabular mt-1 text-2xl font-semibold ${accent ?? 'text-zinc-100'}`}>{value}</div>
      {sub && <div className="tabular mt-0.5 text-xs text-zinc-500">{sub}</div>}
    </div>
  )
}

export function Toggle({
  checked,
  onChange,
  label,
  hint,
}: {
  checked: boolean
  onChange: (v: boolean) => void
  label: string
  hint?: string
}) {
  return (
    <label className="flex cursor-pointer items-start gap-3 py-1.5">
      <button
        type="button"
        role="switch"
        aria-checked={checked}
        onClick={() => onChange(!checked)}
        className={`relative mt-0.5 h-5 w-9 shrink-0 rounded-full transition-colors ${
          checked ? 'bg-me' : 'bg-zinc-700'
        }`}
      >
        <span
          className={`absolute top-0.5 h-4 w-4 rounded-full bg-white transition-all ${checked ? 'left-4.5' : 'left-0.5'}`}
        />
      </button>
      <span>
        <span className="text-sm text-zinc-200">{label}</span>
        {hint && <span className="block text-xs text-zinc-500">{hint}</span>}
      </span>
    </label>
  )
}

export function Slider({
  label,
  value,
  min,
  max,
  step,
  onChange,
  display,
}: {
  label: string
  value: number
  min: number
  max: number
  step: number
  onChange: (v: number) => void
  display: string
}) {
  return (
    <label className="block py-1.5">
      <div className="flex justify-between text-sm">
        <span className="text-zinc-200">{label}</span>
        <span className="tabular text-zinc-400">{display}</span>
      </div>
      <input
        type="range"
        min={min}
        max={max}
        step={step}
        value={value}
        onChange={(e) => onChange(Number(e.target.value))}
        className="mt-1 w-full accent-me"
      />
    </label>
  )
}

export function Button({
  children,
  onClick,
  variant = 'default',
  disabled,
}: {
  children: ReactNode
  onClick: () => void
  variant?: 'default' | 'primary' | 'danger'
  disabled?: boolean
}) {
  const styles = {
    default: 'bg-white/5 hover:bg-white/10 text-zinc-200',
    primary: 'bg-me/90 hover:bg-me text-white',
    danger: 'bg-red-500/80 hover:bg-red-500 text-white',
  }[variant]
  return (
    <button
      type="button"
      onClick={onClick}
      disabled={disabled}
      className={`rounded-md px-3 py-1.5 text-sm font-medium transition-colors disabled:opacity-40 ${styles}`}
    >
      {children}
    </button>
  )
}
