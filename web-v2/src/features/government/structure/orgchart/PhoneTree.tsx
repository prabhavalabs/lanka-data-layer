// The org chart on a phone: the same tree as an indented accordion. No lines, no sideways scroll.
import { ArrowRight } from 'lucide-react'
import { useTranslation } from 'react-i18next'
import type { StructureInstitution, StructurePortfolio } from '@/api/civic'
import { Accordion, AccordionContent, AccordionItem, AccordionTrigger } from '@/components/ui/accordion'
import { Button } from '@/components/ui/button'
import type { Theme } from '@/lib/hooks'
import { fmtInt } from '@/lib/format'
import { cn } from '@/lib/utils'
import { PresidentAvatar } from '../../PresidentAvatar'
import type { MergedTerm } from '../../shared'
import type { PersonRef } from '@/api/civic'
import { L } from '@/i18n/localized'
import { capGroups, countLabel, groupByKind, nameOf } from './model'
import { KindBar, KindList, NewBadge } from './parts'

export type PhoneMinistry = { p: StructurePortfolio; items: StructureInstitution[]; dim: boolean; fresh: boolean }

export function PhoneTree({
  president,
  pm,
  total,
  ministries,
  openKey,
  onOpen,
  theme,
  q,
  onEntity,
  onMinistry,
}: {
  president: MergedTerm | null
  pm: PersonRef | null
  total: number
  ministries: PhoneMinistry[]
  openKey: string | null
  onOpen: (key: string | null) => void
  theme: Theme
  q: string
  onEntity: (key: string) => void
  onMinistry: (key: string) => void
}) {
  const { t } = useTranslation('govdetail')
  return (
    <div className="min-w-0">
      <div className="flex items-center gap-3">
        {president && <PresidentAvatar person={president} size={40} />}
        <div className="min-w-0">
          <p className="t-label">{t('orgchart.president')}</p>
          <p className="truncate text-sm font-semibold text-ink">{president ? <L v={president.name} marker={false} /> : t('orgchart.noPresident')}</p>
        </div>
      </div>
      <div className="mt-2 ml-5 border-l border-line2 pl-4">
        <p className="py-2">
          <span className="t-label block">{t('orgchart.cabinet')}</span>
          <span className="text-sm font-semibold text-ink">
            <span className="t-num">{fmtInt(total)}</span> {t('word.ministries', { count: total })}
          </span>
          {pm && <span className="block text-xs text-ink2">{t('orgchart.primeMinister', { name: pm.name })}</span>}
        </p>
        <Accordion type="single" collapsible value={openKey ?? ''} onValueChange={(v) => onOpen(v || null)} className="border-l border-line2 pl-3">
          {ministries.map(({ p, items, dim, fresh }) => {
            const { groups, more } = capGroups(groupByKind(items))
            return (
              <AccordionItem key={p.portfolio_key} value={p.portfolio_key} className={cn('border-b-line', dim && 'opacity-35')}>
                <AccordionTrigger className="min-h-11 items-center py-2 hover:no-underline">
                  <span className="min-w-0 flex-1">
                    <span className="flex items-center gap-1.5">
                      <span className="text-sm font-medium text-ink">
                        <L v={nameOf(p)} marker={false} />
                      </span>
                      {fresh && <NewBadge />}
                    </span>
                    <span className="mt-1 flex items-center gap-2">
                      <span className="t-num shrink-0 text-xs font-semibold text-ink">{fmtInt(items.length)}</span>
                      <KindBar items={items} theme={theme} />
                    </span>
                  </span>
                </AccordionTrigger>
                <AccordionContent>
                  <p className="sr-only">{countLabel(items.length)}</p>
                  <div className="flex flex-col gap-0.5 pb-1">
                    <KindList
                      groups={groups}
                      theme={theme}
                      q={q}
                      listClassName="flex flex-col gap-0.5"
                      renderName={(i, label) => (
                        <button
                          key={i.item_no}
                          type="button"
                          disabled={!i.entity_key}
                          onClick={() => i.entity_key && onEntity(i.entity_key)}
                          className="min-h-9 rounded px-1 text-left text-[13px] leading-snug text-ink enabled:hover:text-brand-ink"
                        >
                          {label}
                        </button>
                      )}
                    />
                    {more > 0 && <p className="mt-2 text-xs text-ink2">{t('orgchart.more', { n: fmtInt(more) })}</p>}
                    <Button type="button" variant="outline" size="sm" onClick={() => onMinistry(p.portfolio_key)} className="mt-3 h-11 self-start">
                      {t('orgchart.openFull')} <ArrowRight aria-hidden />
                    </Button>
                  </div>
                </AccordionContent>
              </AccordionItem>
            )
          })}
        </Accordion>
      </div>
    </div>
  )
}
