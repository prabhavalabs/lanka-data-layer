// The card that opens from a president's name or face. STUB (wave 1, agent E): HoverCard on hover and focus, Popover on click.
import type { ReactNode } from 'react'
import type { Instrument } from '@/api/civic'
import type { MergedTerm } from './shared'

export type PresidentCardProps = {
  term: MergedTerm
  instruments: Instrument[]
  /** "Show this term": sets z=era and scrolls the strip to the band */
  onShowTerm(term: MergedTerm): void
  /** "What changed in this term": opens What changed with the first and last full list of the term */
  onCompareTerm(term: MergedTerm): void
  /** the trigger, wrapped by the card */
  children: ReactNode
}

export function PresidentCard({ children }: PresidentCardProps) {
  return <>{children}</>
}
