import { useTranslation } from 'react-i18next'
import { DOC_TYPES, type DocType, type GazetteMeta, type TypeFilter } from '@/api/gazettes'
import { Button } from '@/components/ui/button'
import { fmtInt } from '@/lib/format'
import { kindsOf } from './kinds'
import type { useGazetteSearch } from './state'

type S = ReturnType<typeof useGazetteSearch>

/** The types in the order the tabs list them, then "all". */
export const TYPE_TABS: readonly TypeFilter[] = [...DOC_TYPES, 'all']

/** The type's name in the plural, in the reader's language (the tab, the follow summary). */
export function useTypeLabel() {
  const { t } = useTranslation('gazettes')
  // i18n-used: gazettes:type.
  return (type: TypeFilter) => t(`type.${type}`)
}

/** The singular, for one document (the badge of a result). */
export function useTypeName() {
  const { t } = useTranslation('gazettes')
  // i18n-used: gazettes:typeOne.
  return (type: DocType) => t(`typeOne.${type}`)
}

/** How many documents of each type the archive holds, from `/v2/gazettes/meta` (`all` is their sum). */
function countOf(meta: GazetteMeta | undefined, type: TypeFilter): number | undefined {
  const types = meta?.types
  if (!types) return undefined
  if (type === 'all') return types.reduce((n, x) => n + x.count, 0)
  return types.find((x) => x.id === type)?.count
}

/**
 * Which documents the search covers: extraordinary gazettes (what it always searched), the sections of the weekly
 * gazette, Acts, Bills, or all of them. One tab is on at a time; the kind filter below follows it.
 */
export function TypeTabs({ s, meta }: { s: S; meta?: GazetteMeta }) {
  const { t } = useTranslation('gazettes')
  const label = useTypeLabel()
  const current = s.search.type
  const choose = (type: TypeFilter) => {
    if (type === current) return
    // a kind of another type would leave nothing: keep only the kinds the new type has
    const allowed = kindsOf(type) as readonly string[]
    s.set({ type, kind: s.search.kind.filter((k) => allowed.includes(k)) }, { push: true })
  }
  return (
    <div role="group" aria-label={t('types.label')} className="flex flex-wrap gap-1.5">
      {TYPE_TABS.map((type) => {
        const n = countOf(meta, type)
        return (
          <Button key={type} type="button" variant="outline" size="sm" className="h-auto min-h-9 max-w-full rounded-full whitespace-normal aria-pressed:border-ink aria-pressed:bg-bg3" aria-pressed={current === type} onClick={() => choose(type)}>
            {label(type)}
            {n !== undefined && <span className="t-num ml-1.5 font-mono text-[11px] text-ink3">{fmtInt(n)}</span>}
          </Button>
        )
      })}
    </div>
  )
}
