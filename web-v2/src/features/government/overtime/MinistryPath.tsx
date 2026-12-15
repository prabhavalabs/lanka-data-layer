import { Label } from '@/components/ui/label'
import { Button } from '@/components/ui/button'
// The phone's answer to "Where did a ministry come from?": pick one ministry, read its history as a vertical path, newest first (design spec 8.3).
import { useMemo, useState } from 'react'
import { useTranslation } from 'react-i18next'
import type { Lineage, LineageColumn, LineageLink } from '@/api/civic'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { i18n, useLang } from '@/i18n'
import { L } from '@/i18n/localized'
import { fmtInt } from '@/lib/format'
import { fmtDay, GazetteStamp } from '../shared'

type Stop = { column: LineageColumn; key: string; title: string; institutions: number; note: string }

const titleIn = (c: LineageColumn | undefined, key: string) => c?.portfolios.find((p) => p.portfolio_key === key)?.short_title ?? key

/** Walk back from a ministry in the newest list: each step follows the biggest band that fed it. */
export function pathFor(lineage: Lineage, key: string): Stop[] {
  const cols = [...lineage.columns].sort((a, b) => b.effective_from.localeCompare(a.effective_from))
  const stops: Stop[] = []
  let cur = key
  for (let i = 0; i < cols.length; i++) {
    const c = cols[i]
    const p = c.portfolios.find((x) => x.portfolio_key === cur)
    if (!p) break
    const prev = cols[i + 1]
    const incoming: LineageLink[] = prev ? lineage.links.filter((l) => l.to_doc === c.doc_id && l.to_key === cur && l.from_doc === prev.doc_id).sort((a, b) => b.institutions - a.institutions) : []
    let note = prev ? i18n.t('govdetail:path.noteNew') : i18n.t('govdetail:path.noteOldest')
    if (incoming.length) {
      const [main, ...rest] = incoming
      const mainName = titleIn(prev, main.from_key)
      const same = main.from_key === cur && main.relation === 'same'
      const others = rest.map((l) => `${titleIn(prev, l.from_key)} (${fmtInt(l.institutions)})`)
      const head = same
        ? rest.length
          ? i18n.t('govdetail:path.noteKept', { n: fmtInt(main.institutions) })
          : i18n.t('govdetail:path.noteSame')
        : main.relation === 'renamed'
          ? i18n.t('govdetail:path.noteRenamed', { name: mainName })
          : main.relation === 'successor'
            ? i18n.t('govdetail:path.noteSuccessor', { name: mainName })
            : i18n.t('govdetail:path.noteFrom', { n: fmtInt(main.institutions), name: mainName })
      const gained = fmtInt(rest.reduce((n, l) => n + l.institutions, 0))
      const list = others.slice(0, 2).join(', ')
      const more = others.length ? (others.length > 2 ? i18n.t('govdetail:path.gainedMore', { n: gained, list, more: fmtInt(others.length - 2) }) : i18n.t('govdetail:path.gained', { n: gained, list })) : ''
      note = head + more
      cur = main.from_key
    }
    stops.push({ column: c, key: p.portfolio_key, title: p.short_title, institutions: p.institutions, note })
    if (!incoming.length) break
  }
  return stops
}

export function MinistryPath({ lineage, onAt }: { lineage: Lineage; onAt(iso: string): void }) {
  const { t } = useTranslation('govdetail')
  const lang = useLang()
  const newest = useMemo(() => [...lineage.columns].sort((a, b) => b.effective_from.localeCompare(a.effective_from))[0], [lineage])
  const options = useMemo(() => [...(newest?.portfolios ?? [])].sort((a, b) => a.short_title.localeCompare(b.short_title)), [newest])
  const [key, setKey] = useState<string>(() => [...(newest?.portfolios ?? [])].sort((a, b) => b.institutions - a.institutions)[0]?.portfolio_key ?? '')
  // the notes are worded when the path is built, so a language switch rebuilds it
  // eslint-disable-next-line react-hooks/exhaustive-deps
  const stops = useMemo(() => (key ? pathFor(lineage, key) : []), [lineage, key, lang])
  if (!newest) return null

  return (
    <div className="flex flex-col gap-4">
      <Label className="flex flex-col items-stretch gap-1.5 text-xs text-ink2">
        <span className="t-label">{t('path.follow')}</span>
        <Select value={key} onValueChange={setKey}>
          <SelectTrigger className="h-11 text-sm" aria-label={t('path.follow')}>
            <SelectValue placeholder={t('path.pick')} />
          </SelectTrigger>
          <SelectContent>
            {options.map((p) => (
              <SelectItem key={p.portfolio_key} value={p.portfolio_key}>
                <L v={p.short_title} marker={false} />
              </SelectItem>
            ))}
          </SelectContent>
        </Select>
      </Label>
      {stops.length === 0 ? (
        <p className="text-sm text-ink2">{t('path.prompt')}</p>
      ) : (
        <ol className="ml-2 flex flex-col border-l-2 border-line2">
          {stops.map((s, i) => (
            <li key={s.column.doc_id} className="relative pb-4 pl-5 last:pb-0">
              <span className={`absolute top-[11px] -left-[7px] size-3 rounded-full border-2 border-bg ${i === 0 ? 'bg-brand' : 'bg-ink2'}`} aria-hidden />
              <Button variant="inline" type="button" onClick={() => onAt(s.column.effective_from)} className="pressable-flat -my-1 flex min-h-11 w-full flex-col items-start gap-0.5 rounded-lg py-1 text-left" aria-label={t('path.stopLabel', { date: fmtDay(s.column.effective_from), title: s.title, items: t('count.institutions', { count: s.institutions, n: fmtInt(s.institutions) }) })}>
                <span className="flex w-full items-baseline gap-2">
                  <span className="t-num shrink-0 text-xs text-ink2">{fmtDay(s.column.effective_from)}</span>
                  <span className="min-w-0 flex-1 text-sm font-semibold text-ink">
                    <L v={s.title} marker={false} />
                  </span>
                  <span className="t-num shrink-0 text-sm text-ink">{fmtInt(s.institutions)}</span>
                </span>
                <span className="text-xs text-ink2">{s.note}</span>
              </Button>
              <div className="mt-1">
                <GazetteStamp docId={s.column.doc_id} number={s.column.number} />
              </div>
            </li>
          ))}
        </ol>
      )}
    </div>
  )
}
