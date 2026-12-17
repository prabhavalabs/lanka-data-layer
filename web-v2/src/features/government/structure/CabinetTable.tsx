import { ScrollArea } from '@/components/ui/scroll-area'
import { Table, TableHeader, TableBody, TableRow, TableHead, TableCell, TableCaption } from '@/components/ui/table'
import { Button } from '@/components/ui/button'
// "Who is in the Cabinet on this day?": one row per ministry in the gazette's order, then the deputy and state ministers.
// One full-width block under whichever layout is on screen, so there are no columns to level. A name appears only where a gazette prints it.
import { useQuery } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'
import { officesQuery, shortOf, type Holder, type Structure, type StructurePortfolio } from '@/api/civic'
import { L } from '@/i18n/localized'
import { fmtInt } from '@/lib/format'
import { useMediaQuery } from '@/lib/hooks'
import { cn } from '@/lib/utils'
import { HolderLine, PersonAvatar, PersonLink, REVIEW_RING, Stamp } from '@/features/people/shared'
import { fmtDay, Question } from '../shared'

/** The date a ministry's current arrangement began, or "—". */
const sinceOf = (p: StructurePortfolio) => ((p.holder_state === 'known' || p.holder_state === 'held_by_president') && p.holder ? fmtDay(p.holder.from) : '—')
const proofOf = (p: StructurePortfolio) => p.holder?.evidence ?? p.last_holder?.end_evidence ?? null
const info = (p: StructurePortfolio) => (p.holder_state ? { holder_state: p.holder_state, holder: p.holder, other_holders: p.other_holders, last_holder: p.last_holder } : null)

function PeopleList({ title, items, id }: { title: string; items: Holder[]; id: string }) {
  const { t } = useTranslation('people')
  if (!items.length) return null
  return (
    <section aria-labelledby={id}>
      <h3 id={id} className="t-label mb-1">
        {title} · <span className="t-num">{fmtInt(items.length)}</span>
      </h3>
      <ul className="divide-y divide-line rounded-xl border border-line bg-bg2">
        {items.map((h) => (
          <li key={`${h.person_key}-${h.office_key}`} className="grid grid-cols-[auto_minmax(0,1fr)_auto] items-center gap-x-3 gap-y-0.5 px-4 py-2.5 max-sm:grid-cols-[auto_minmax(0,1fr)]">
            <PersonAvatar person={h} size={28} className={cn(!h.verified && REVIEW_RING)} />
            <div className="min-w-0 text-sm">
              <PersonLink person={h} className="font-medium text-ink" />
              <p className="truncate text-xs text-ink2">
                <L v={h.title_printed ?? h.office_key} marker={false} /> · <span className="t-num">{t('cabinet.since', { date: fmtDay(h.from) })}</span>
              </p>
            </div>
            <div className="max-sm:col-start-2 max-sm:justify-self-start">
              <Stamp ev={h.evidence} />
            </div>
          </li>
        ))}
      </ul>
    </section>
  )
}

export function CabinetTable({ s, at, onMinistry }: { s: Structure; at: string; onMinistry(key: string): void }) {
  const { t } = useTranslation('people')
  const wide = useMediaQuery('(min-width: 640px)')
  const offices = useQuery(officesQuery(at))
  // the offices read is for the date it was asked for; the structure on screen can still be the previous day's while the next loads
  const o = offices.data && offices.data.data.at === at ? offices.data.data : null
  const rows = s.portfolios.filter((p) => p.holder_state)
  if (!rows.length) return null
  const cov = s.holders_coverage?.from ?? null

  return (
    <section id="cabinet-table" aria-labelledby="cabinet-q" className="mt-5 flex scroll-mt-32 flex-col gap-4">
      <Question id="cabinet-q" title={t('cabinet.title')} note={t('cabinet.note')} />
      {wide ? (
        <ScrollArea axis="horizontal" className="rounded-xl border border-line bg-bg2">
          <Table className="w-full table-fixed border-collapse text-left text-sm">
            <TableCaption className="sr-only">{t('cabinet.caption', { date: fmtDay(at) })}</TableCaption>
            <colgroup>
              <col className="w-12" />
              <col className="w-[34%]" />
              <col />
              <col className="w-36" />
              <col className="w-14" />
            </colgroup>
            <TableHeader>
              <TableRow className="border-b border-line text-ink2">
                <TableHead scope="col" className="t-label px-4 py-2.5 font-normal">
                  {t('cabinet.col.seq')}
                </TableHead>
                <TableHead scope="col" className="t-label px-2 py-2.5 font-normal">
                  {t('cabinet.col.ministry')}
                </TableHead>
                <TableHead scope="col" className="t-label px-2 py-2.5 font-normal">
                  {t('cabinet.col.minister')}
                </TableHead>
                <TableHead scope="col" className="t-label px-2 py-2.5 font-normal">
                  {t('cabinet.col.since')}
                </TableHead>
                <TableHead scope="col" className="t-label px-2 py-2.5 text-right font-normal">
                  {t('cabinet.col.proof')}
                </TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {rows.map((p) => (
                <TableRow key={`${p.doc_id}-${p.seq}`} className="border-b border-line align-top last:border-b-0">
                  <TableCell className="t-label t-num px-4 py-3">{String(p.seq).padStart(2, '0')}</TableCell>
                  <TableCell className="px-2 py-3">
                    <Button variant="inline" type="button" onClick={() => onMinistry(p.portfolio_key)} data-ministry={p.portfolio_key} title={p.title} className="rounded-sm text-left font-medium text-ink underline-offset-2 hover:text-brand-ink hover:underline">
                      <L v={shortOf(p)} marker={false} />
                    </Button>
                  </TableCell>
                  <TableCell className="px-2 py-2.5">
                    <HolderLine info={info(p)!} coverageFrom={cov} cell />
                  </TableCell>
                  <TableCell className="t-num px-2 py-3 text-ink2">{sinceOf(p)}</TableCell>
                  <TableCell className="px-2 py-2 text-right">
                    <div className="flex justify-end">
                      <Stamp ev={proofOf(p)} />
                    </div>
                  </TableCell>
                </TableRow>
              ))}
            </TableBody>
          </Table>
        </ScrollArea>
      ) : (
        <ol className="divide-y divide-line rounded-xl border border-line bg-bg2" aria-label={t('cabinet.caption', { date: fmtDay(at) })}>
          {rows.map((p) => (
            <li key={`${p.doc_id}-${p.seq}`} className="flex flex-col gap-1.5 px-4 py-3">
              <Button variant="inline" type="button" onClick={() => onMinistry(p.portfolio_key)} data-ministry={p.portfolio_key} className="self-start rounded-sm text-left text-sm font-semibold text-ink">
                <span className="t-label t-num mr-2">{String(p.seq).padStart(2, '0')}</span>
                <L v={shortOf(p)} marker={false} />
              </Button>
              <HolderLine info={info(p)!} coverageFrom={cov} />
            </li>
          ))}
        </ol>
      )}
      {o && (
        <div className="flex flex-col gap-5">
          <PeopleList id="cabinet-deputies" title={t('cabinet.deputies')} items={o.deputy_ministers} />
          <PeopleList id="cabinet-state" title={t('cabinet.state')} items={o.state_ministers} />
          {(o.unmatched.deputy_ministers.length > 0 || o.unmatched.state_ministers.length > 0) && (
            <div className="flex flex-col gap-3">
              <p className="max-w-[62ch] text-sm text-ink2">{t('cabinet.unmatchedNote')}</p>
              <PeopleList id="cabinet-unmatched-deputies" title={t('cabinet.unmatchedDeputies')} items={o.unmatched.deputy_ministers} />
              <PeopleList id="cabinet-unmatched-state" title={t('cabinet.unmatchedState')} items={o.unmatched.state_ministers} />
            </div>
          )}
        </div>
      )}
    </section>
  )
}
