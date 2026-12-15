import { Button } from '@/components/ui/button'
// The president row: neutral grey bands (never a party colour) with a sticky chip, a face and a name, that stays at the left edge of the visible part of its band.
import type { ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import type { Instrument } from '@/api/civic'
import { PresidentAvatar } from '../PresidentAvatar'
import { PresidentCard } from '../PresidentCard'
import { fmtDay, type MergedTerm } from '../shared'
import { cn } from '@/lib/utils'
import { START_ISO, type Geo, type Scale } from './scale'

export type EraBandsProps = {
  terms: MergedTerm[]
  instruments: Instrument[]
  scale: Scale
  geo: Geo
  /** 'time': a face scrolls to that president's era card; otherwise it opens the president card */
  mode: 'date' | 'compare' | 'time'
  onPresident(personKey: string): void
  onShowTerm(term: MergedTerm): void
  onCompareTerm(term: MergedTerm): void
}

/** how much of the chip fits in a band this wide */
export const chipFor = (w: number): 'name' | 'short' | 'face' | 'rule' => (w >= 150 ? 'name' : w >= 90 ? 'short' : w >= 36 ? 'face' : 'rule')

export type Band = { term: MergedTerm; from: string; to: string; x0: number; w: number }
export function bandsOf(terms: MergedTerm[], scale: Scale): Band[] {
  const out: Band[] = []
  for (const term of terms) {
    const to = term.to === null || term.to > scale.endIso ? scale.endIso : term.to
    if (to <= START_ISO) continue
    const from = term.from < START_ISO ? START_ISO : term.from
    const x0 = scale.x(from)
    // the first band reaches back to the left edge, the last forward to the right edge, so no ground shows through
    const left = out.length === 0 ? 0 : x0
    const right = to >= scale.endIso ? scale.width : scale.x(to)
    out.push({ term, from, to, x0: left, w: Math.max(0, right - left) })
  }
  return out
}

export function EraBands({ terms, instruments, scale, geo, mode, onPresident, onShowTerm, onCompareTerm }: EraBandsProps) {
  const { t } = useTranslation('government')
  const bands = bandsOf(terms, scale)
  if (!bands.length) return <div aria-hidden className="absolute inset-x-0 top-0 bg-bg3/55" style={{ height: geo.axis }} />
  return (
    <div className="absolute inset-0" style={{ height: geo.axis }}>
      {bands.map((b, i) => {
        const { term } = b
        const chip = chipFor(b.w)
        const acting = term.basis === 'acting' && !term.acting_from
        const range = t('timeline.span', { from: fmtDay(term.from), to: fmtDay(term.to) })
        const label = t('timeline.band', { office: acting ? t('office.acting') : t('office.president'), name: term.name, range })
        const face = <PresidentAvatar person={term} size={28} />
        const body: ReactNode = (
          <>
            {face}
            {(chip === 'name' || chip === 'short') && (
              <span className="min-w-0 truncate text-xs font-semibold text-ink">
                {acting && <span className="font-normal text-ink2">{t('timeline.acting')} </span>}
                {chip === 'name' ? term.name : term.short_name}
              </span>
            )}
          </>
        )
        const button = (
          <Button variant="inline"
            type="button"
            aria-label={label}
            onClick={mode === 'time' ? () => onPresident(term.person_key) : undefined}
            className={cn(
              'pressable flex h-9 max-w-full items-center gap-1.5 rounded-full p-0.5 text-left outline-none focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-brand',
              chip === 'name' || chip === 'short' ? 'pr-2.5' : '',
              '[@media(hover:hover)_and_(pointer:fine)]:hover:bg-bg2/70',
            )}
          >
            {body}
          </Button>
        )
        return (
          <div
            key={`${term.person_key}-${term.from}`}
            data-band={term.person_key}
            className={cn('absolute top-0 border-line2', i > 0 && 'border-l', acting ? 'hatch text-ink3 bg-bg3/55' : i % 2 ? 'bg-bg3/55' : 'bg-bg4/40')}
            style={{ left: b.x0, width: b.w, height: geo.axis }}
          >
            {chip === 'rule' ? (
              <div title={label} className="h-0.5 bg-line2" />
            ) : (
              <div className="sticky z-10 flex items-center" style={{ left: 'calc(var(--fade-l, 0px) + 8px)', height: geo.faces, width: 'max-content', maxWidth: Math.max(0, b.w - 16) }}>
                {mode === 'time' ? (
                  button
                ) : (
                  <PresidentCard term={term} instruments={instruments} onShowTerm={onShowTerm} onCompareTerm={onCompareTerm}>
                    {button}
                  </PresidentCard>
                )}
              </div>
            )}
          </div>
        )
      })}
    </div>
  )
}
