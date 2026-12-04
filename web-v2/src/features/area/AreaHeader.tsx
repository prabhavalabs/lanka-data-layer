import { ChevronRight, Download, GitCompareArrows, Map as MapIcon } from 'lucide-react'
import { Fragment } from 'react'
import { useTranslation } from 'react-i18next'
import { Link, useNavigate } from 'react-router'
import type { AreaProfile } from '@/api/types'
import { LocatorMap } from '@/components/charts/LocatorMap'
import { PcodePlate } from '@/components/common/bits'
import { Button } from '@/components/ui/button'
import { useLang } from '@/i18n'
import { L } from '@/i18n/localized'
import { fmtArea, fmtCoord } from '@/lib/format'

// Level names are UI strings (area:level.*, area:plural.*), looked up by the area's level.
export const LEVEL_KEYS = ['country', 'province', 'district', 'ds', 'gn'] as const
/** plural of the area's own level: its siblings (a country's siblings are the provinces) */
export const SIBLING_KEYS = ['provinces', 'provinces', 'districts', 'ds', 'gn'] as const
/** plural of the level below: its children */
export const CHILD_KEYS = ['provinces', 'districts', 'ds', 'gn', 'subunits'] as const
const NAME_ORDER = ['en', 'si', 'ta'] as const

function download(name: string, mime: string, text: string) {
  const url = URL.createObjectURL(new Blob([text], { type: mime }))
  const a = document.createElement('a')
  a.href = url
  a.download = name
  a.click()
  window.setTimeout(() => URL.revokeObjectURL(url), 500)
}

export function AreaHeader({ profile }: { profile: AreaProfile }) {
  const { area, breadcrumb, meta, children } = profile
  const navigate = useNavigate()
  const { t } = useTranslation('area')
  const lang = useLang()
  // the area's name in the two other languages, shown quietly under the heading
  const otherNames = NAME_ORDER.filter((c) => c !== lang)
    .map((c) => ({ c, text: area.name[c] }))
    .filter((n) => n.text)
  // [lon, lat]; tolerate antipodal centroids from rings wound the non-d3 way
  const [lon, lat] = area.centroid[1] < 0 ? [area.centroid[0] + 180, -area.centroid[1]] : area.centroid
  const csv = () =>
    download(
      `${area.pcode}-profile-${meta.data_version}.csv`,
      'text/csv',
      ['pcode,name,population_2024,density_per_km2,change_2012_2024_pct,hospital_min', ...children.map((c) => [c.pcode, `"${c.name.en}"`, c.population, c.density.toFixed(1), c.change.toFixed(2), c.hospitalMin.toFixed(1)].join(','))].join('\n'),
    )
  const geojson = () =>
    download(
      `${area.pcode}.geojson`,
      'application/geo+json',
      JSON.stringify({ type: 'FeatureCollection', features: [{ type: 'Feature', properties: { pcode: area.pcode, name_en: area.name.en, data_version: meta.data_version }, geometry: { type: 'Point', coordinates: [+lon.toFixed(6), +lat.toFixed(6)] } }] }, null, 2),
    )

  return (
    <header className="grid grid-cols-1 gap-x-12 gap-y-8 lg:grid-cols-[minmax(0,1fr)_268px]">
      <div className="min-w-0">
        <nav aria-label={t('header.breadcrumb')} className="flex flex-wrap items-center gap-1 font-mono text-[12px] text-ink3">
          <Link to="/explore" className="rounded-sm hover:text-ink">
            {t('header.areas')}
          </Link>
          {breadcrumb.map((b, i) => (
            <Fragment key={b.pcode}>
              <ChevronRight className="size-3 opacity-60" aria-hidden />
              {i === breadcrumb.length - 1 ? (
                <span aria-current="page" className="text-ink2">
                  <L v={b.name} marker={false} />
                </span>
              ) : (
                <Link to={`/area/${b.pcode}`} className="rounded-sm hover:text-ink">
                  <L v={b.name} marker={false} />
                </Link>
              )}
            </Fragment>
          ))}
        </nav>

        <div className="mt-7 flex items-center gap-3 font-mono text-[11.5px] tracking-[0.06em] text-ink3 uppercase">
          <span>{t(`level.${LEVEL_KEYS[area.level]}`)}</span>
          <span className="h-px w-8 bg-line2" />
          <span>ADM{area.level}</span>
        </div>
        <div className="mt-2.5 flex flex-wrap items-center gap-x-5 gap-y-3">
          <h1 className="t-h1">
            <L v={area.name} />
          </h1>
          <PcodePlate code={area.pcode} size="lg" copyable />
        </div>
        <p className="mt-3 flex flex-wrap items-baseline gap-x-3 gap-y-1 text-[1.2rem] text-ink2">
          {otherNames.map((n, i) => (
            <Fragment key={n.c}>
              {i > 0 && (
                <span aria-hidden className="text-line2">
                  /
                </span>
              )}
              <span lang={n.c}>{n.text}</span>
            </Fragment>
          ))}
        </p>

        <dl className="mt-7 flex flex-wrap gap-x-8 gap-y-3 border-t border-line pt-4 font-mono text-[12.5px]">
          {(
            [
              [t('header.centroid'), fmtCoord(lat, lon)],
              [t('header.area'), `${fmtArea(area.areaKm2 || profile.headline.find((h) => h.id === 'area.land')?.value || 0)} km²`],
              [t('header.dataVersion'), meta.data_version],
            ] as const
          ).map(([k, v]) => (
            <div key={k}>
              <dt className="text-[10.5px] tracking-[0.04em] text-ink3">{k}</dt>
              <dd className="t-num mt-0.5 text-ink">{v}</dd>
            </div>
          ))}
        </dl>

        <div className="mt-7 flex flex-wrap items-center gap-2">
          <Button asChild>
            <Link to={`/explore?area=${area.pcode}`}>
              <MapIcon />
              {t('header.openMap')}
            </Link>
          </Button>
          <Button variant="outline" onClick={csv}>
            <Download />
            CSV
          </Button>
          <Button variant="outline" onClick={geojson}>
            <Download />
            GeoJSON
          </Button>
          <Button variant="ghost" asChild>
            <Link to={`/explore?area=${area.pcode}&compare=1`}>
              <GitCompareArrows />
              {t('header.compare')}
            </Link>
          </Button>
        </div>
      </div>

      <figure className="surface ticks self-start p-3 shadow-[var(--shadow-sm)] max-lg:mx-auto max-lg:w-full max-lg:max-w-[268px]">
        <figcaption className="flex items-center justify-between px-1 pb-2 font-mono text-[10.5px] text-ink3">
          <span className="uppercase">{t('header.locator')}</span>
          <span>{t('header.clickDistrict')}</span>
        </figcaption>
        <div className="hairline-grid overflow-hidden rounded-md border border-line bg-bg">
          <LocatorMap pcode={area.pcode} onPick={(p) => navigate(`/area/${p}`)} graticule />
        </div>
      </figure>
    </header>
  )
}
