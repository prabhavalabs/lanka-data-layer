import { useTranslation } from 'react-i18next'
import { Link } from 'react-router'
import type { StatusPayload } from '@/api/status'
import { cn } from '@/lib/utils'
import { rowsOf, type Row } from './model'
import { Block, RowSkeleton, StateIcon, StateWord } from './parts'
import { useSentence } from './sentences'

const KNOWN = ['api', 'database', 'store', 'worker', 'archive', 'freshness', 'backups'] as const
type KnownId = (typeof KNOWN)[number]
const isKnown = (id: string): id is KnownId => (KNOWN as readonly string[]).includes(id)

/** One row per part of the service, in a fixed order. "Website" is `ok` whenever this page rendered, and says only that. */
export function Components({ data, failed }: { data?: StatusPayload; failed: boolean }) {
  const { t } = useTranslation('status')
  const sentence = useSentence()
  const rows: Row[] = data ? rowsOf(data) : failed ? KNOWN.map((id) => ({ id, state: 'unknown', params: {} })) : []
  const all: Row[] = [{ id: 'website', state: 'ok', params: {} }, ...rows]
  const loading = !data && !failed

  return (
    <Block id="parts" title={t('parts.heading')}>
      <ul>
        {loading
          ? Array.from({ length: 8 }, (_, i) => <RowSkeleton key={i} />)
          : all.map((r) => {
              const unchecked = failed && r.id !== 'website' && !data
              const state = unchecked ? 'unknown' : r.state
              const s = sentence(r, data, unchecked)
              const name = r.id === 'website' || isKnown(r.id) ? t(`parts.${r.id}`) : t('parts.other')
              return (
                <li
                  key={r.id}
                  className={cn(
                    'grid grid-cols-[1.5rem_minmax(0,1fr)_auto] items-baseline gap-x-3 gap-y-1 border-t border-line px-4 py-3.5 first:border-t-0 sm:px-5',
                    'md:grid-cols-[1.5rem_minmax(9rem,13rem)_minmax(8rem,12rem)_minmax(0,1fr)_auto] md:gap-x-4',
                  )}
                >
                  <StateIcon state={state} className="translate-y-0.5" />
                  <span className="text-sm font-medium">{name}</span>
                  <StateWord state={state} className="col-start-3 text-right md:col-start-auto md:text-left" />
                  <span lang={s.en ? 'en' : undefined} className="t-num col-span-2 col-start-2 min-w-0 text-sm text-ink2 md:col-span-1 md:col-start-auto">
                    {s.text}
                  </span>
                  {r.id === 'freshness' && data?.sources ? (
                    <Link to="#freshness" className="link-draw col-start-2 text-[13px] text-ink2 hover:text-ink md:col-start-auto md:justify-self-end">
                      {t('parts.seeBelow')}
                    </Link>
                  ) : (
                    <span className="hidden md:block" />
                  )}
                </li>
              )
            })}
      </ul>
    </Block>
  )
}
