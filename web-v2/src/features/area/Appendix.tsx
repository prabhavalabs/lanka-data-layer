import { Button } from '@/components/ui/button'
import { ArrowUpRight, Info } from 'lucide-react'
import { Trans, useTranslation } from 'react-i18next'
import { Link } from 'react-router'
import type { AreaProfile } from '@/api/types'
import { CodeBlock } from '@/components/common/CodeBlock'
import { isSample } from '@/api/types'
import { Eyebrow, LicenceLight, PcodePlate, Reveal, SampleMark } from '@/components/common/bits'
import { L, useLocalizedText } from '@/i18n/localized'
import { API, SITE } from '@/lib/site'
import { LEVEL_KEYS, SIBLING_KEYS } from './AreaHeader'

export function PostalAndNeighbours({ profile }: { profile: AreaProfile }) {
  const { t } = useTranslation('area')
  const { area, postal, neighbours } = profile
  return (
    <Reveal className="grid grid-cols-1 gap-x-12 gap-y-10 lg:grid-cols-2">
      <section aria-labelledby="postal-title">
        <div className="flex flex-wrap items-center gap-3">
          <Eyebrow>{t('appendix.postalEyebrow')}</Eyebrow>
          {isSample(profile.sample, 'postal') && <SampleMark />}
        </div>
        <h2 id="postal-title" className="mt-3 text-[15px] font-semibold text-ink">
          <Trans t={t} i18nKey="appendix.postalHeading" components={{ 1: <L v={area.name} /> }} />
        </h2>
        <ul className="mt-4 flex flex-wrap gap-2">
          {postal.map((p) => (
            <li key={p.code} className="inline-flex h-8 items-center gap-2 rounded-lg border border-line bg-bg2 pr-3 pl-1 text-[13px] text-ink2">
              <span className="t-num rounded-[5px] bg-bg3 px-1.5 py-0.5 font-mono text-[11.5px] font-medium text-ink">{p.code}</span>
              <L v={p.name} marker={false} />
            </li>
          ))}
        </ul>
      </section>
      <section aria-labelledby="neighbours-title">
        <div className="flex flex-wrap items-center gap-3">
          <Eyebrow>{t('appendix.neighboursEyebrow')}</Eyebrow>
          {isSample(profile.sample, 'neighbours') && <SampleMark title={t('appendix.neighboursSample')} />}
        </div>
        <h2 id="neighbours-title" className="mt-3 text-[15px] font-semibold text-ink">
          {t('appendix.neighboursHeading', { kind: t(`plural.${SIBLING_KEYS[area.level]}`) })}
        </h2>
        <ul className="mt-4 flex flex-wrap gap-2">
          {neighbours.map((n) => (
            <li key={n.pcode}>
              <Button asChild variant="inline">
                <Link to={`/area/${n.pcode}`} className="pressable inline-flex h-8 items-center gap-2 rounded-lg border border-line bg-bg2 pr-3 pl-1 text-[13px] font-medium text-ink hover:border-ink3/60 hover:bg-bg3">
                  <PcodePlate code={n.pcode} size="sm" />
                  <L v={n.name} marker={false} />
                </Link>
              </Button>
            </li>
          ))}
        </ul>
      </section>
    </Reveal>
  )
}

const LIMITS = ['limitCensus', 'limitTravel', 'limitLand', 'limitElections'] as const

export function SourcesAndLimits({ profile }: { profile: AreaProfile }) {
  const { t } = useTranslation('area')
  const text = useLocalizedText()
  const { area, meta } = profile
  const url = `${SITE}/area/${area.pcode}`
  const cite = t('appendix.cite', { name: text(area.name), level: t(`level.${LEVEL_KEYS[area.level]}`).toLowerCase(), pcode: area.pcode, version: meta.data_version, url })
  const embed = `<iframe src="${url}/embed?v=${meta.data_version}"\n  width="100%" height="520" loading="lazy"\n  title="${area.name.en} — Lanka Data Layer"></iframe>`
  return (
    <Reveal as="section" className="surface ticks shadow-[var(--shadow-sm)]">
      <div className="grid grid-cols-1 lg:grid-cols-[minmax(0,1.15fr)_minmax(0,1fr)]">
        <div className="p-5 sm:p-7">
          <Eyebrow>{t('appendix.sourcesEyebrow')}</Eyebrow>
          <h2 className="t-h3 mt-3">{t('appendix.sourcesHeading')}</h2>
          <ul className="mt-5 divide-y divide-line border-y border-line">
            {meta.source.map((s) => (
              <li key={s.title} className="flex items-start justify-between gap-4 py-3">
                <div className="min-w-0">
                  <a href={s.url} target="_blank" rel="noreferrer" className="group inline-flex items-center gap-1 text-[14px] font-medium text-ink hover:text-brand-ink">
                    <span className="link-draw">{s.title}</span>
                    <ArrowUpRight className="size-3.5 shrink-0 text-ink3 group-hover:text-brand-ink" />
                  </a>
                  <div className="mt-0.5 text-[12.5px] text-ink2">{s.publisher}</div>
                </div>
              </li>
            ))}
          </ul>
          <div className="mt-5 flex flex-col gap-2.5">
            {meta.licences.map((l) => (
              <div key={l.id} className="flex flex-wrap items-center gap-x-3 gap-y-1.5 text-[12.5px] text-ink2">
                <LicenceLight status={l.status} />
                <span className="font-mono text-[11.5px] text-ink">{l.id}</span>
                <span className="min-w-0">{l.attribution}</span>
              </div>
            ))}
          </div>
          <p className="mt-5 flex items-start gap-2 rounded-lg border border-line bg-bg3/60 px-3 py-2.5 text-[12.5px] leading-relaxed text-ink2">
            <Info className="mt-0.5 size-3.5 shrink-0 text-ink3" />
            <span>
              <span className="font-medium text-ink">{t('appendix.completeness', { status: meta.completeness.status === 'complete' ? t('appendix.statusComplete') : t('appendix.statusPartial') })}</span> {meta.completeness.note ?? (profile.sample?.length ? t('appendix.noteSample') : t('appendix.noteAll'))}
            </span>
          </p>
          <h3 className="mt-7 text-[13px] font-medium text-ink">{t('appendix.limitsHeading')}</h3>
          <ul className="mt-2.5 space-y-2 text-[13.5px] leading-relaxed text-ink2">
            {LIMITS.map((l) => (
              <li key={l} className="flex gap-2.5">
                <span aria-hidden className="mt-[9px] h-px w-3 shrink-0 bg-ink3" />
                {t(`appendix.${l}`)}
              </li>
            ))}
          </ul>
        </div>
        <div className="min-w-0 border-line p-5 max-lg:border-t sm:p-7 lg:border-l">
          <Eyebrow>{t('appendix.embedEyebrow')}</Eyebrow>
          <h3 className="mt-3 text-[15px] font-semibold text-ink">{t('appendix.embedHeading')}</h3>
          <p className="mt-1.5 text-[13.5px] text-ink2">{t('appendix.embedBody', { version: meta.data_version })}</p>
          <CodeBlock className="mt-5" wrap lang="text" title="cite" code={cite} />
          <CodeBlock className="mt-3" lang="text" title="embed.html" code={embed} />
          <CodeBlock className="mt-3" lang="bash" title="api" code={`curl ${API}/areas/${area.pcode}`} />
        </div>
      </div>
    </Reveal>
  )
}
