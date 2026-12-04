// One side of the "What changed" pickers. STUB (wave 1, agent B): the searchable combobox with faces and quick picks.
import { useId } from 'react'
import type { Instrument } from '@/api/civic'
import { fmtDay, type MergedTerm } from './shared'

export type GazettePickerProps = {
  /** "From" or "To" */
  label: string
  /** the chosen day, ISO */
  value: string
  /** the day chosen in the other picker, ISO (shown disabled with "already chosen") */
  other: string
  /** the gazettes that can be chosen, newest first */
  options: Instrument[]
  terms: MergedTerm[]
  onChange(iso: string): void
}

export function GazettePicker({ label, value, options, onChange }: GazettePickerProps) {
  const id = useId()
  const has = options.some((o) => o.effective_from === value)
  return (
    <div className="flex min-w-0 flex-col gap-1.5">
      <label htmlFor={id} className="text-xs font-medium text-ink2">
        {label}
      </label>
      <select
        id={id}
        value={value}
        onChange={(e) => onChange(e.target.value)}
        className="h-10 min-w-0 rounded-xl border border-line2 bg-bg2 px-3 text-base text-ink outline-none focus-visible:border-brand focus-visible:ring-2 focus-visible:ring-brand/30 sm:text-sm"
      >
        {!has && <option value={value}>{fmtDay(value)}</option>}
        {options.map((b) => (
          <option key={b.doc_id} value={b.effective_from}>
            {fmtDay(b.effective_from)} · Gazette {b.number}
          </option>
        ))}
      </select>
    </div>
  )
}
