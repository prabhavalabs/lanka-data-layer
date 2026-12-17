import { Button } from '@/components/ui/button'
// Where a ministry acts: the districts its gazettes name most, as links to their area profiles
// (docs/architecture-v2/13-civic-record.md §2.5). One quiet line above the tabs; nothing when the record has no place.
import { useQuery } from '@tanstack/react-query'
import { MapPin } from 'lucide-react'
import { useTranslation } from 'react-i18next'
import { Link } from 'react-router'
import { familyPlacesQuery } from '@/api/places'
import { SampleMark } from '@/components/common/bits'
import { L } from '@/i18n/localized'
import { fmtInt } from '@/lib/format'

const SHOWN = 5

export function MinistryPlaces({ familyKey }: { familyKey?: string | null }) {
  const { t } = useTranslation('government')
  const q = useQuery(familyPlacesQuery(familyKey))
  const d = q.data?.data
  if (!d || d.places.length === 0) return null
  // districts first; provinces only when the gazettes name no district
  const districts = d.places.filter((p) => p.level === 2)
  const top = (districts.length ? districts : d.places).slice(0, SHOWN)
  return (
    <div className="mb-2.5 flex flex-wrap items-center gap-x-2 gap-y-1.5 text-xs text-ink2">
      <span className="inline-flex items-center gap-1 font-medium text-ink">
        <MapPin className="size-3.5 text-ink3" aria-hidden />
        {t('ministry.places.label')}
      </span>
      <ul className="contents">
        {top.map((p) => (
          <li key={p.pcode}>
            <Button asChild variant="inline">
              <Link
                to={`/area/${encodeURIComponent(p.pcode)}#government`}
                className="pressable inline-flex min-h-6 max-w-full items-center gap-1.5 rounded-md border border-line bg-bg3 px-1.5 [overflow-wrap:anywhere] text-ink2 hover:border-line2 hover:bg-bg4 hover:text-brand-ink max-sm:min-h-8"
              >
                <L v={{ en: p.name, si: p.name_si, ta: p.name_ta }} marker={false} />
                <span className="t-num text-ink3">{fmtInt(p.count)}</span>
              </Link>
            </Button>
          </li>
        ))}
      </ul>
      <span className="text-ink3">
        {t('ministry.places.note', { placed: fmtInt(d.placed), total: fmtInt(d.gazettes), from: d.first_year ?? '', to: d.last_year ?? '' })}
      </span>
      {q.data?.sample && <SampleMark />}
    </div>
  )
}
