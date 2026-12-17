import { Collapsible, CollapsibleContent, CollapsibleTrigger } from '@/components/ui/collapsible'
import { FinanceAccess } from '@/features/finances/FinanceAccess'
import { Button } from '@/components/ui/button'
import { useCallback } from 'react'
import { useTranslation } from 'react-i18next'
import { About } from '@/features/finances/About'
import { Composition } from '@/features/finances/Composition'
import { FunctionSplit } from '@/features/finances/Function'
import { Headline } from '@/features/finances/Headline'
import { Ministries } from '@/features/finances/Ministries'
import { Overview } from '@/features/finances/Overview'
import { Performance } from '@/features/finances/Performance'
import { Sectors } from '@/features/finances/Sectors'
import { useBudgetState } from '@/features/finances/useBudget'

const JUMPS = ['now', 'balance', 'spending', 'function', 'sectors', 'ministries', 'performance'] as const

const scrollToSection = (id: string) => document.getElementById(id)?.scrollIntoView({ behavior: window.matchMedia('(prefers-reduced-motion: reduce)').matches ? 'auto' : 'smooth' })

/** /finances: what the government earns, spends and owes, and how each ministry's money was used. */
export default function Finances() {
  const { t } = useTranslation('finances')
  const { set } = useBudgetState()
  // choosing a head in the table or the bars opens its history, further down the page
  const pick = useCallback(
    (head: string) => {
      set({ head })
      scrollToSection('performance')
    },
    [set],
  )
  // a sector's heads are shown in the ministry table, filtered to them
  const showHeads = useCallback(
    (sector: string) => {
      set({ sector })
      scrollToSection('ministries')
    },
    [set],
  )
  return (
    <div className="mx-auto max-w-[1240px] px-5 pt-28 pb-16 sm:px-8 sm:pt-32">
      <header className="max-w-[72ch]">
        <p className="t-label">{t('page.eyebrow')}</p>
        <h1 className="t-h1 mt-2">{t('page.title')}</h1>
        <p className="t-lead mt-3">{t('page.lead')}</p>
        <Collapsible>
          <nav aria-label={t('page.jumpLabel')} className="mt-5 flex flex-wrap gap-2">
            {JUMPS.map((id) => (
              <Button asChild key={id} variant="inline">
                <a href={`#${id}`} className="pressable inline-flex h-8 items-center rounded-full border border-line2 bg-bg2/60 px-3 text-[12.5px] text-ink2 hover:text-ink">
                  {t(`page.jump.${id}`)}
                </a>
              </Button>
            ))}
            <CollapsibleTrigger asChild>
              <Button variant="outline" size="sm" className="rounded-full text-[12.5px] data-[state=open]:bg-bg3">API &amp; MCP</Button>
            </CollapsibleTrigger>
          </nav>
          <CollapsibleContent><FinanceAccess /></CollapsibleContent>
        </Collapsible>
      </header>
      <Headline />
      <Overview />
      <Composition />
      <FunctionSplit />
      <Sectors onShowHeads={showHeads} />
      <Ministries onPickHead={pick} />
      <Performance />
      <About />
    </div>
  )
}
