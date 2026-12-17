import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { isSample, type AreaProfile } from '@/api/types'
import { Legend } from '@/components/charts/chartKit'
import { ClimateBars } from '@/components/charts/ClimateBars'
import { LineChart } from '@/components/charts/LineChart'
import { Pyramid } from '@/components/charts/Pyramid'
import { AccessBars, ShareBars } from '@/components/charts/RowBars'
import { StackBar } from '@/components/charts/StackBar'
import { intlLocale } from '@/i18n'
import { useLocalizedText } from '@/i18n/localized'
import { fmt1, fmtCompact, fmtInt, fmtList, fmtPct, fmtSigned } from '@/lib/format'
import { useTheme } from '@/lib/hooks'
import { categorical, ramp } from '@/lib/palettes'
import { accessRowLabel, landClassLabel } from './labels'
import { ChartTitle, Fact, MiniTable, SectionCard, ViewToggle, type View } from './SectionCard'

const sum = (xs: number[]) => xs.reduce((s, x) => s + x, 0)
const pct = fmtPct
/** Month name for a 0-based month index, in the reader's language (the payload's months are English abbreviations, always Jan to Dec). */
const monthName = (i: number, month: 'short' | 'long' = 'short') => new Intl.DateTimeFormat(intlLocale(), { month, timeZone: 'UTC' }).format(Date.UTC(2001, i, 1))

/* ------------------------------ People ------------------------------ */
export function PeopleSection({ profile }: { profile: AreaProfile }) {
  const { t } = useTranslation('area')
  const [theme] = useTheme()
  const [view, setView] = useState<View>('chart')
  const p = ramp('people', theme)
  const male = p[3]
  const female = p[5]
  const { pyramid, popSeries, area } = profile
  const old = pyramid.slice(13)
  const young = pyramid.slice(0, 3)
  const old24 = sum(old.map((r) => r.m + r.f))
  const old12 = sum(old.map((r) => r.m0 + r.f0))
  const young24 = sum(young.map((r) => r.m + r.f))
  const young12 = sum(young.map((r) => r.m0 + r.f0))
  const first = popSeries[0]
  const last = popSeries[popSeries.length - 1]
  const growth = ((last.value - first.value) / first.value) * 100
  return (
    <SectionCard
      id="people"
      n="01"
      kicker={t('people.kicker')}
      title={t('people.title', { now: pct(old24), then: pct(old12), year: first.year })}
      lead={t(growth >= 0 ? 'people.leadGrew' : 'people.leadFell', { pct: pct(Math.abs(growth)) })}
      actions={<ViewToggle value={view} onChange={setView} label={t('people.viewLabel')} />}
      source={t('people.source', { last: last.year, first: first.year, version: profile.meta.data_version })}
      href={`/explore?indicator=age.65plus&area=${area.pcode}`}
    >
      <div className="grid grid-cols-1 gap-x-10 gap-y-8 lg:grid-cols-[minmax(0,1.2fr)_minmax(0,1fr)]">
        <div className="min-w-0">
          <ChartTitle sample={isSample(profile.sample, 'pyramid')} sub={t('people.pyramidSub')}>
            {t('people.pyramidTitle')}
          </ChartTitle>
          {view === 'chart' ? (
            <>
              <Legend
                className="mb-3"
                items={[
                  { label: t('people.maleYear', { year: last.year }), color: male },
                  { label: t('people.femaleYear', { year: last.year }), color: female },
                  { label: `${first.year}`, color: 'var(--ink)', kind: 'outline' },
                ]}
              />
              <Pyramid rows={pyramid} male={male} female={female} yearNow={last.year} yearThen={first.year} />
            </>
          ) : (
            <MiniTable
              caption={t('people.tableCaption')}
              head={[t('people.age'), t('people.maleYear', { year: last.year }), t('people.femaleYear', { year: last.year }), t('people.maleYear', { year: first.year }), t('people.femaleYear', { year: first.year })]}
              rows={[...pyramid].reverse().map((r) => [r.age, pct(r.m, 2), pct(r.f, 2), pct(r.m0, 2), pct(r.f0, 2)])}
            />
          )}
        </div>
        <div className="min-w-0">
          <ChartTitle sample={isSample(profile.sample, 'popSeries')} sub={t('people.seriesSub', { change: fmtSigned(growth), count: last.year - first.year })}>
            {t('people.seriesTitle', { from: first.year, to: last.year })}
          </ChartTitle>
          <LineChart
            data={popSeries.map((d) => ({ x: d.year, y: d.value }))}
            color={p[4]}
            unit={t('people.seriesUnit')}
            label={t('people.seriesLabel')}
            yFmt={fmtCompact}
            dots={false}
            height={176}
            ariaLabel={t('people.seriesAria', { from: first.year, to: last.year })}
          />
          <dl className="mt-6 grid grid-cols-3 gap-4 border-t border-line pt-5">
            <Fact label={t('people.over65')} value={pct(old24)} note={t('people.pts', { n: fmtSigned(old24 - old12) })} />
            <Fact label={t('people.under15')} value={pct(young24)} note={t('people.pts', { n: fmtSigned(young24 - young12) })} />
            <Fact label={t('people.aged15to64')} value={pct(100 - old24 - young24)} note={t('people.pts', { n: fmtSigned(old12 + young12 - old24 - young24) })} />
          </dl>
        </div>
      </div>
    </SectionCard>
  )
}

/* ------------------------------ Access ------------------------------ */
export function AccessSection({ profile }: { profile: AreaProfile }) {
  const { t } = useTranslation('area')
  const text = useLocalizedText()
  const [theme] = useTheme()
  const a = ramp('access', theme)
  const h = profile.access[0]
  const diff = h.minutes - h.national
  const minutes = fmtInt(h.minutes)
  const title =
    Math.abs(diff) < 0.5
      ? profile.area.level === 0
        ? t('access.titleRoad', { minutes })
        : t('access.titleInline', { minutes })
      : t(diff < 0 ? 'access.titleFewer' : 'access.titleMore', { minutes, diff: fmtInt(Math.abs(diff)) })
  const rows = profile.access.map((r) => ({ ...r, label: accessRowLabel(t, r.id, r.label) }))
  return (
    <SectionCard
      id="access"
      n="02"
      kicker={t('access.kicker')}
      title={title}
      lead={t('access.lead', { share: fmtInt(h.within30) })}
      source={t('access.source', { version: profile.meta.data_version })}
      href={`/explore?indicator=access.hospital.drive_min&area=${profile.area.pcode}`}
      sample={isSample(profile.sample, 'access')}
    >
      <Legend
        className="mb-4"
        items={[
          { label: text(profile.area.name), color: a[4] },
          { label: t('access.nationalMean'), color: 'var(--ink2)', kind: 'tick' },
          { label: t('access.within30'), color: a[2] },
        ]}
      />
      <AccessBars rows={rows} bar={a[4]} cell={a[2]} />
    </SectionCard>
  )
}

/* ------------------------------ Land ------------------------------ */
// identity colours: fixed slot per class, never re-ordered by value
const LAND_SLOT: Record<string, number> = { tree: 5, crop: 2, built: 4, water: 3, other: 7 }

export function LandSection({ profile }: { profile: AreaProfile }) {
  const { t } = useTranslation('area')
  const [theme] = useTheme()
  const cat = categorical(theme)
  const b = ramp('built', theme)
  const segs = profile.land.map((l) => ({ ...l, label: landClassLabel(t, l.id, l.label), color: cat[LAND_SLOT[l.id] ?? 7] }))
  const topLand = [...profile.land].sort((x, y) => y.share - x.share)[0]
  const top = { ...topLand, label: landClassLabel(t, topLand.id, topLand.label) }
  const built = profile.built
  const b75 = built[0]
  const b25 = built.find((d) => d.year === 2025) ?? built[built.length - 2]
  return (
    <SectionCard
      id="land"
      n="03"
      kicker={t('land.kicker')}
      title={t('land.title', { top: top.label, share: pct(top.share, 0), factor: fmt1(b25.share / b75.share), year: b75.year })}
      source={t('land.source', { version: profile.meta.data_version })}
      href={`/explore?indicator=built.share&area=${profile.area.pcode}`}
    >
      <div className="grid grid-cols-1 gap-x-10 gap-y-9 lg:grid-cols-2">
        <div className="min-w-0">
          <ChartTitle sample={isSample(profile.sample, 'land')} sub={profile.real && !isSample(profile.sample, 'land') ? t('land.coverSubLive') : t('land.coverSub')}>
            {t('land.coverTitle')}
          </ChartTitle>
          <StackBar segments={segs} ariaLabel={t('land.coverAria', { list: fmtList(segs.map((s) => `${s.label} ${pct(s.share, 0)}`)) })} />
          <ul className="mt-5 text-[13px]">
            {segs.map((s) => (
              <li key={s.id} className="flex items-center gap-2 border-b border-line py-[7px]">
                <span className="size-2.5 shrink-0 rounded-[2px]" style={{ background: s.color }} />
                <span className="text-ink2">{s.label}</span>
                <span className="t-num ml-auto font-medium text-ink">{pct(s.share)}</span>
              </li>
            ))}
          </ul>
        </div>
        <div className="min-w-0">
          <ChartTitle sample={isSample(profile.sample, 'built')} sub={t('land.builtSub', { from: pct(b75.share), y0: b75.year, to: pct(b25.share), y1: b25.year })}>
            {t('land.builtTitle')}
          </ChartTitle>
          <Legend
            className="mb-2"
            items={[
              { label: t('land.observed'), color: b[4], kind: 'line' },
              { label: t('land.modelled'), color: b[4], kind: 'dashed' },
            ]}
          />
          <LineChart
            data={built.map((d) => ({ x: d.year, y: d.share }))}
            color={b[4]}
            unit={t('land.builtUnit')}
            label={t('land.builtLabel')}
            yFmt={(v) => (Number.isInteger(v) ? fmtInt(v) : fmt1(v))}
            zero
            modelledFrom={2030}
            height={200}
            ariaLabel={t('land.builtAria')}
          />
        </div>
      </div>
    </SectionCard>
  )
}

/* ------------------------------ Climate ------------------------------ */
export function ClimateSection({ profile }: { profile: AreaProfile }) {
  const { t } = useTranslation('area')
  const [theme] = useTheme()
  const [view, setView] = useState<View>('chart')
  const w = ramp('water', theme)
  const warm = ramp('built', theme)[4]
  // the payload's months are English abbreviations for Jan to Dec in order: show them in the reader's language
  const c = profile.climate.map((d, i) => ({ ...d, month: monthName(i), long: monthName(i, 'long') }))
  const wet = [...c].sort((x, y) => y.rain - x.rain)[0]
  const dry = [...c].sort((x, y) => x.rain - y.rain)[0]
  const meanTemp = sum(c.map((d) => d.temp)) / 12
  const total = sum(c.map((d) => d.rain))
  const normal = sum(c.map((d) => (d.lo + d.hi) / 2))
  const outside = c.filter((d) => d.rain < d.lo || d.rain > d.hi).length
  // live data ships monthly normals only: no observed year, so no normal range to compare against
  const normals = c.every((d) => d.lo === d.hi)
  return (
    <SectionCard
      id="climate"
      n="04"
      kicker={t('climate.kicker')}
      title={t('climate.title', { wet: wet.long, wetMm: fmtInt(wet.rain), dry: dry.long, dryMm: fmtInt(dry.rain) })}
      lead={normals ? t('climate.leadNormals', { rain: fmtInt(total), temp: fmt1(meanTemp) }) : outside ? t('climate.leadOutside', { n: fmtInt(outside) }) : t('climate.leadInside')}
      actions={<ViewToggle value={view} onChange={setView} label={t('climate.viewLabel')} />}
      source={t(normals ? 'climate.sourceNormals' : 'climate.sourceObserved', { version: profile.meta.data_version })}
      href={`/explore?indicator=rain.annual&area=${profile.area.pcode}`}
      sample={isSample(profile.sample, 'climate')}
    >
      <div className="grid grid-cols-1 gap-x-10 gap-y-8 lg:grid-cols-[minmax(0,1fr)_190px]">
        <div className="min-w-0">
          {view === 'chart' ? (
            <>
              <Legend
                className="mb-3"
                items={[
                  { label: normals ? t('climate.legendNormal') : t('climate.legendRain'), color: w[4] },
                  ...(normals ? [] : [{ label: t('climate.legendRange'), color: 'var(--ink3)', kind: 'band' as const }]),
                  { label: t('climate.legendTemp'), color: warm, kind: 'line' },
                ]}
              />
              <ClimateBars data={c} rain={w[4]} temp={warm} />
            </>
          ) : (
            <MiniTable
              caption={t('climate.tableCaption')}
              head={[t('climate.colMonth'), t('climate.colRain'), t('climate.colLow'), t('climate.colHigh'), t('climate.colTemp')]}
              rows={c.map((d) => [d.month, fmtInt(d.rain), fmtInt(d.lo), fmtInt(d.hi), fmt1(d.temp)])}
            />
          )}
        </div>
        <dl className="grid grid-cols-3 content-start gap-x-4 gap-y-6 border-line max-lg:border-t max-lg:pt-5 lg:grid-cols-1 lg:border-l lg:pl-7">
          <Fact label={t('climate.annualRain')} value={`${fmtInt(total)} mm`} note={normals ? t('climate.normalYear') : t('climate.vsNormal', { pct: fmtSigned(((total - normal) / normal) * 100) })} />
          <Fact label={t('climate.wettest')} value={wet.month} note={`${fmtInt(wet.rain)} mm`} />
          <Fact label={t('climate.meanTemp')} value={`${fmt1(meanTemp)} °C`} note={`${fmt1(Math.min(...c.map((d) => d.temp)))}–${fmt1(Math.max(...c.map((d) => d.temp)))} °C`} />
        </dl>
      </div>
    </SectionCard>
  )
}

/* ------------------------------ Elections ------------------------------ */
export function ElectionsSection({ profile }: { profile: AreaProfile }) {
  const { t } = useTranslation('area')
  const [theme] = useTheme()
  const cat = categorical(theme)
  const e = profile.elections
  const rows = e.map((r, i) => ({ id: r.party, label: r.party === 'Others' ? t('elections.others') : r.party, share: r.share, value: r.votes, color: r.party === 'Others' ? cat[7] : cat[i] }))
  const ranked = e.filter((r) => r.party !== 'Others').sort((x, y) => y.share - x.share)
  const total = sum(e.map((r) => r.votes))
  return (
    <SectionCard
      id="elections"
      n="05"
      kicker={t('elections.kicker')}
      title={t('elections.title', { party: ranked[0].party, share: pct(ranked[0].share), lead: fmt1(ranked[0].share - ranked[1].share), second: ranked[1].party })}
      source={t('elections.source', { version: profile.meta.data_version })}
      href="/data?theme=elections"
      hrefLabel={t('elections.seeDatasets')}
      sample={isSample(profile.sample, 'elections')}
    >
      <div className="grid grid-cols-1 gap-x-10 gap-y-8 lg:grid-cols-[minmax(0,1fr)_190px]">
        <div className="min-w-0">
          <ShareBars rows={rows} valueFmt={fmtInt} valueLabel={t('elections.votes')} />
          <p className="mt-4 border-l-2 border-line2 pl-3 text-[12.5px] leading-relaxed text-ink2">
            {t('elections.note')}
          </p>
        </div>
        <dl className="grid grid-cols-3 content-start gap-x-4 gap-y-6 border-line max-lg:border-t max-lg:pt-5 lg:grid-cols-1 lg:border-l lg:pl-7">
          <Fact label={t('elections.validVotes')} value={fmtCompact(total)} note={fmtInt(total)} />
          <Fact label={t('elections.lead')} value={t('elections.leadValue', { n: fmt1(ranked[0].share - ranked[1].share) })} note={t('elections.leadNote', { a: ranked[0].party, b: ranked[1].party })} />
          <Fact label={t('elections.partiesShown')} value={fmtInt(ranked.length)} note={t('elections.plusOthers')} />
        </dl>
      </div>
    </SectionCard>
  )
}

/** The live profile only charts categories present in the published area response. */
export function PublishedSection({ profile, id }: { profile: AreaProfile; id: 'people' | 'access' | 'land' }) {
  const { t } = useTranslation('area')
  const [theme] = useTheme()
  const [view, setView] = useState<View>('chart')
  const data = profile.breakdowns?.[id]
  if (!data) return null
  const title = t(`published.${id}`)
  const maximum = id === 'land' ? 100 : Math.max(1, ...data.rows.map((r) => r.value))
  const labels: Record<string, string> = {
    clinic: t('facilities.clinic'),
    college: t('facilities.college'),
    doctors: t('facilities.doctors'),
    fire_station: t('facilities.fire_station'),
    hospital: t('facilities.hospital'),
    pharmacy: t('facilities.pharmacy'),
    police: t('facilities.police'),
    post_office: t('facilities.post_office'),
    school: t('facilities.school'),
    university: t('facilities.university'),
  }
  const rows = data.rows.map(({ id: key, value }) => ({
    name: id === 'land' ? landClassLabel(t, key, key) : labels[key] ?? key,
    formatted: id === 'land' ? fmtPct(value) : fmtInt(value),
    width: (value / maximum) * 100,
  }))
  return (
    <SectionCard id={id} n={{ people: '01', access: '02', land: '03' }[id]}
      kicker={`${t(`nav.${id}`)} · ${data.period}`} title={title}
      lead={id === 'access' ? t('published.mapped') : undefined}
      actions={<ViewToggle value={view} onChange={setView} label={title} />}
      source={`${data.dataset} · ${profile.meta.data_version}`} href={`/data/${data.dataset}`} hrefLabel={t('published.dataset')}>
      {view === 'table' ? (
        <MiniTable caption={title} head={[t(`nav.${id}`), data.period]} rows={rows.map((r) => [r.name, r.formatted])} />
      ) : (
        <dl className="space-y-3">
          {rows.map((r) => (
            <div key={r.name} className="grid grid-cols-[minmax(0,1fr)_auto] items-center gap-x-4 gap-y-1 text-sm sm:grid-cols-[minmax(8rem,1fr)_3fr]">
              <dt className="text-ink2">{r.name}</dt>
              <dd className="t-num flex items-center justify-end gap-3 max-sm:contents">
                <span aria-hidden className="h-2.5 grow overflow-hidden rounded-sm bg-bg3 max-sm:col-span-2 max-sm:row-start-2">
                  <span className="block h-full rounded-sm" style={{ width: `${r.width}%`, background: ramp(id === 'land' ? 'vegetation' : id, theme)[4] }} />
                </span>
                <span className="min-w-20 text-right font-medium">{r.formatted}</span>
              </dd>
            </div>
          ))}
        </dl>
      )}
    </SectionCard>
  )
}
