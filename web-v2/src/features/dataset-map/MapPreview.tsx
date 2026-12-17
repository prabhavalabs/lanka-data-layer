import { Skeleton } from '@/components/ui/skeleton'
// The frame of a dataset's map preview. Its size is fixed by its aspect ratio before anything loads, so the
// page does not move when the map arrives; MapLibre and the workspace engine load with the first preview.
import { lazy, Suspense } from 'react'
import { useTranslation } from 'react-i18next'
import { cn } from '@/lib/utils'

const DatasetMapPreview = lazy(() => import('./DatasetMapPreview'))

export function MapPreview({ id, title, boundaryLevel, className }: { id: string; title: string; /** boundaries: the one admin level drawn */ boundaryLevel?: number; className?: string }) {
  const { t } = useTranslation('dataset')
  return (
    <figure className={cn('relative m-0 aspect-[16/10] w-full overflow-hidden rounded-lg border border-line bg-bg3 max-sm:aspect-[4/3]', className)}>
      <figcaption className="sr-only">{t('chart.preview.label', { title })}</figcaption>
      <Skeleton className="absolute inset-0 rounded-none" aria-hidden />
      <Suspense fallback={null}>
        <DatasetMapPreview id={id} boundaryLevel={boundaryLevel} />
      </Suspense>
    </figure>
  )
}
