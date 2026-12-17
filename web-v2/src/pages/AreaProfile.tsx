import { useQuery } from '@tanstack/react-query'
import { Trans, useTranslation } from 'react-i18next'
import { Link, useParams } from 'react-router'
import { hasPlaceGovernment } from '@/api/places'
import { areaProfileQuery } from '@/api/queries'
import { Alert, AlertDescription } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import { PostalAndNeighbours, SourcesAndLimits } from '@/features/area/Appendix'
import { AreaHeader } from '@/features/area/AreaHeader'
import { AreaSkeleton } from '@/features/area/AreaSkeleton'
import { ChildrenTable } from '@/features/area/ChildrenTable'
import { GovernmentSection } from '@/features/area/GovernmentSection'
import { HeadlineStrip } from '@/features/area/HeadlineStrip'
import { RankSection } from '@/features/area/RankSection'
import { SectionNav } from '@/features/area/SectionNav'
import { RequestId } from '@/components/common/RequestId'
import { ClimateSection, PublishedSection } from '@/features/area/sections'

export default function AreaProfile() {
  const { t } = useTranslation('area')
  const { pcode = 'LK' } = useParams()
  const { data, isPending, isError, error, refetch } = useQuery(areaProfileQuery(pcode.toUpperCase()))

  return (
    <div className="mx-auto max-w-[1240px] px-5 pt-28 pb-24 sm:px-8">
      {isPending ? (
        <AreaSkeleton />
      ) : isError || !data ? (
        <div className="surface mx-auto mt-10 max-w-md p-8 text-center">
          <h1 className="t-h3">{t('error.title')}</h1>
          <p className="mt-2 text-sm text-ink2">
            <Trans t={t} i18nKey="error.body" values={{ pcode }} components={{ 1: <span className="font-mono text-ink" /> }} />
          </p>
          <RequestId error={error} className="mt-2" />
          <div className="mt-5 flex justify-center gap-2">
            <Button variant="outline" onClick={() => void refetch()}>
              {t('error.retry')}
            </Button>
            <Button asChild>
              <Link to="/area/LK">{t('error.home')}</Link>
            </Button>
          </div>
        </div>
      ) : (
        <article key={data.area.pcode}>
          <AreaHeader profile={data} />
          {data.censusUnderReview && (
            <Alert className="mt-6">
              <AlertDescription>{t('censusReview')}</AlertDescription>
            </Alert>
          )}
          <div className="mt-12">
            <HeadlineStrip profile={data} />
          </div>
          {!!data.ranks.length && <div className="mt-16"><RankSection profile={data} /></div>}
          <div className="mt-16 grid grid-cols-1 gap-x-10 lg:grid-cols-[132px_minmax(0,1fr)]">
            <SectionNav omit={[
              'elections', ...(['people', 'access', 'land'] as const).filter((key) => !data.breakdowns?.[key]),
              ...(!data.climate.length ? ['climate'] : []),
              ...(!hasPlaceGovernment(data.area.level) ? ['government'] : []),
              ...(!data.children.length ? ['sub-units'] : []),
            ]} />
            <div className="flex min-w-0 flex-col gap-8">
              <PublishedSection profile={data} id="people" />
              <PublishedSection profile={data} id="access" />
              <PublishedSection profile={data} id="land" />
              {!!data.climate.length && <ClimateSection profile={data} />}
              <GovernmentSection profile={data} n="05" />
              {!!data.children.length && <div className="mt-8"><ChildrenTable profile={data} /></div>}
            </div>
          </div>
          {!!data.postal.length && <div className="mt-20"><PostalAndNeighbours profile={data} /></div>}
          <div className="mt-16">
            <SourcesAndLimits profile={data} />
          </div>
        </article>
      )}
    </div>
  )
}
