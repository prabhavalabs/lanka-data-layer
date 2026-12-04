// Ministry cards: one per ministry, in the gazette's order, on one grid so every row lines up and the last row is full.
import { useTranslation } from 'react-i18next'
import { Skeleton } from '@/components/ui/skeleton'
import { useTheme } from '@/lib/hooks'
import { fmtInt } from '@/lib/format'
import { Question } from '../shared'
import { MinistryCard } from './MinistryCard'
import type { LayoutProps } from './types'

/**
 * Where card `i` of `n` goes. Three across from 1024px (a six-track grid, each card two tracks), two across from 640px, one below.
 * The last row is always full: at 1024px a remainder of 2 gives two cards of three tracks, a remainder of 1 one card of six tracks
 * whose rows flow in three columns; at 640px an odd last card spans both.
 */
function place(i: number, n: number): { card: string; list: string } {
  let card = 'lg:col-span-2'
  let list = ''
  const rest = n % 3
  if (rest === 2 && i >= n - 2) card = 'lg:col-span-3'
  if (rest === 1 && i === n - 1) {
    card = 'lg:col-span-6'
    list = 'lg:columns-3 lg:min-h-0'
  }
  if (n % 2 === 1 && i === n - 1) {
    card += ' sm:max-lg:col-span-2'
    list += ' sm:max-lg:columns-2 sm:max-lg:min-h-0'
  }
  return { card, list }
}

export function CardsSkeleton({ n = 6 }: { n?: number }) {
  const { t } = useTranslation('govdetail')
  return (
    <div className="grid grid-cols-1 gap-4 sm:grid-cols-2 lg:grid-cols-3" aria-busy aria-label={t('cards.loading')}>
      {Array.from({ length: n }, (_, i) => (
        <Skeleton key={i} className="h-[388px] rounded-xl" />
      ))}
    </div>
  )
}

export function Cards({ portfolios, all, q, onEntity, onMinistry, coverageFrom }: LayoutProps) {
  const { t } = useTranslation('govdetail')
  const [theme] = useTheme()
  const byKey = new Map(all.map((p) => [p.portfolio_key, p]))
  const n = portfolios.length
  return (
    <section aria-labelledby="gov-cards-q" className="flex flex-col gap-4">
      <Question id="gov-cards-q" title={t('cards.title')} note={t('cards.note')} />
      <div className="grid grid-cols-1 gap-x-4 gap-y-4 sm:grid-cols-2 lg:grid-cols-6" role="list" aria-label={t('count.ministries', { count: n, n: fmtInt(n) })}>
        {portfolios.map((p, i) => {
          const { card, list } = place(i, n)
          return <MinistryCard key={`${p.doc_id}-${p.seq}`} p={p} full={byKey.get(p.portfolio_key) ?? p} q={q} theme={theme} onEntity={onEntity} onMinistry={onMinistry} coverageFrom={coverageFrom} className={card} listClassName={list} />
        })}
      </div>
    </section>
  )
}
