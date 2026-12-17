import { Button } from '@/components/ui/button'
import { ArrowRight } from 'lucide-react'
import { Trans, useTranslation } from 'react-i18next'
import { Link, useNavigate } from 'react-router'
import type { AreaProfile, RankItem } from '@/api/types'
import { Legend } from '@/components/charts/chartKit'
import { RankStrip } from '@/components/charts/RankStrip'
import { isSample } from '@/api/types'
import { Eyebrow, Reveal, SampleMark } from '@/components/common/bits'
import { useLang } from '@/i18n'
import { L, useLocalizedText } from '@/i18n/localized'
import { fmt1, fmtInt, fmtPct } from '@/lib/format'
import { SIBLING_KEYS } from './AreaHeader'
import { rankLabel, unitLabel } from './labels'

// English ordinals (3rd); Sinhala and Tamil put the ordinal suffix in the sentence itself, so they get the plain number
const ordinal = (n: number) => {
  const s = ['th', 'st', 'nd', 'rd']
  const v = n % 100
  return `${n}${s[(v - 20) % 10] ?? s[v] ?? s[0]}`
}
export const rankFmt = (unit: string) => (v: number) => (unit === '%' ? fmtPct(v) : unit === 'min' ? fmt1(v) : fmtInt(v))

function RankCell({ item, profile }: { item: RankItem; profile: AreaProfile }) {
  const navigate = useNavigate()
  const { t } = useTranslation('area')
  const lang = useLang()
  const { area } = profile
  const fmt = rankFmt(item.unit)
  const label = rankLabel(t, item.indicator, item.label)
  return (
    <div className="flex min-w-0 flex-col bg-bg2 p-4 sm:p-5">
      <div className="flex items-start justify-between gap-3">
        <h3 className="text-[13px] font-medium text-ink">{label}</h3>
        <Button asChild variant="inline">
          <Link to={`/explore?indicator=${item.indicator}&area=${area.pcode}`} aria-label={t('rank.openAria', { label })} className="pressable -m-1.5 grid size-7 shrink-0 place-items-center rounded-md text-ink3 hover:bg-bg3 hover:text-ink">
            <ArrowRight className="size-3.5" />
          </Link>
        </Button>
      </div>
      <p className="mt-2 flex flex-wrap items-baseline gap-x-2 gap-y-1">
        <span className="t-num text-[22px] leading-none font-semibold tracking-[-0.03em] text-ink">{fmt(item.value)}</span>
        {item.unit !== '%' && <span className="text-[12px] text-ink2">{unitLabel(t, item.unit)}</span>}
        <span className="t-num ml-auto font-mono text-[11px] text-ink3">{area.level === 0 ? t('rank.nationalValue') : t('rank.position', { rank: lang === 'en' ? ordinal(item.rank) : fmtInt(item.rank), of: fmtInt(item.of) })}</span>
      </p>
      <div className="mt-3">
        <RankStrip points={item.siblings} current={area.pcode} value={item.value} national={item.national} fmt={fmt} label={label} onPick={(p) => navigate(`/area/${p}`)} />
      </div>
    </div>
  )
}

export function RankSection({ profile }: { profile: AreaProfile }) {
  const { t } = useTranslation('area')
  const text = useLocalizedText()
  const { area } = profile
  const sib = t(`plural.${SIBLING_KEYS[area.level]}`)
  return (
    <section aria-labelledby="ranks-title">
      <Reveal>
        <div className="flex flex-wrap items-end justify-between gap-x-8 gap-y-3">
          <div>
            <div className="flex flex-wrap items-center gap-3">
              <Eyebrow>{t('rank.eyebrow')}</Eyebrow>
              {isSample(profile.sample, 'ranks') && <SampleMark />}
            </div>
            <h2 id="ranks-title" className="t-h3 mt-3">
              {area.level === 0 ? (
                t('rank.headingNational')
              ) : (
                <Trans t={t} i18nKey="rank.heading" values={{ n: profile.ranks[0] ? fmtInt(profile.ranks[0].of) : '', kind: sib }} components={{ 1: <L v={area.name} /> }} />
              )}
            </h2>
          </div>
          <Legend
            items={[
              { label: text(area.name), color: 'var(--brand)', kind: 'dot' },
              { label: t('rank.legendOther', { kind: sib }), color: 'color-mix(in oklab, var(--ink3) 55%, transparent)', kind: 'dot' },
              ...(area.level === 0 ? [] : [{ label: t('rank.legendNational'), color: 'var(--ink2)', kind: 'tick' as const }]),
            ]}
          />
        </div>
        <div className="mt-5 grid grid-cols-1 gap-px overflow-hidden rounded-[14px] border border-line bg-line shadow-[var(--shadow-sm)] sm:grid-cols-2 sm:max-lg:grid-fill-2 lg:grid-cols-3 lg:grid-fill-3">
          {profile.ranks.map((r) => (
            <RankCell key={r.indicator} item={r} profile={profile} />
          ))}
        </div>
      </Reveal>
    </section>
  )
}
