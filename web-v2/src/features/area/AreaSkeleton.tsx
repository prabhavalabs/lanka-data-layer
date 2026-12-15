import { Skeleton } from '@/components/ui/skeleton'
import { useTranslation } from 'react-i18next'

export function AreaSkeleton() {
  const { t } = useTranslation('area')
  return (
    <div aria-busy="true" aria-label={t('skeleton.loading')}>
      <div className="grid grid-cols-1 gap-x-12 gap-y-8 lg:grid-cols-[minmax(0,1fr)_268px]">
        <div>
          <Skeleton className="h-3.5 w-52" />
          <Skeleton className="mt-8 h-3 w-28" />
          <Skeleton className="mt-3 h-12 w-[min(360px,80%)]" />
          <Skeleton className="mt-4 h-6 w-48" />
          <div className="mt-8 flex gap-8 border-t border-line pt-4">
            <Skeleton className="h-8 w-36" />
            <Skeleton className="h-8 w-20" />
            <Skeleton className="h-8 w-24" />
          </div>
          <div className="mt-7 flex gap-2">
            <Skeleton className="h-9 w-32 rounded-lg" />
            <Skeleton className="h-9 w-20 rounded-lg" />
            <Skeleton className="h-9 w-24 rounded-lg" />
          </div>
        </div>
        <div className="surface p-3 max-lg:hidden">
          <Skeleton className="h-[370px] w-full" />
        </div>
      </div>
      <div className="mt-12 grid grid-cols-2 gap-px overflow-hidden rounded-[14px] border border-line bg-line lg:grid-cols-4">
        {[0, 1, 2, 3].map((i) => (
          <div key={i} className="bg-bg2 p-5">
            <Skeleton className="h-3 w-20" />
            <Skeleton className="mt-4 h-8 w-32" />
            <Skeleton className="mt-6 h-3 w-24" />
          </div>
        ))}
      </div>
      <div className="mt-16 grid grid-cols-1 gap-px overflow-hidden rounded-[14px] border border-line bg-line sm:grid-cols-2 lg:grid-cols-3">
        {[0, 1, 2, 3, 4, 5].map((i) => (
          <div key={i} className="bg-bg2 p-5">
            <Skeleton className="h-3 w-28" />
            <Skeleton className="mt-3 h-6 w-20" />
            <Skeleton className="mt-5 h-10 w-full" />
          </div>
        ))}
      </div>
      <div className="surface mt-16 p-7">
        <Skeleton className="h-3 w-24" />
        <Skeleton className="mt-4 h-6 w-[min(520px,90%)]" />
        <Skeleton className="mt-8 h-72 w-full" />
      </div>
    </div>
  )
}
