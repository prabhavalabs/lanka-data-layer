import { useQuery } from '@tanstack/react-query'
import { statusQuery } from '@/api/status'
import { RequestId } from '@/components/common/RequestId'
import { ArchiveBlock } from '@/features/status/ArchiveBlock'
import { Components } from '@/features/status/Components'
import { Freshness } from '@/features/status/Freshness'
import { Headline } from '@/features/status/Headline'
import { Incidents } from '@/features/status/Incidents'
import { Operators } from '@/features/status/Operators'

/** /status: one calm sentence, then one row per part of the service. Refreshes itself every minute while the tab is visible. */
export default function Status() {
  const q = useQuery({
    ...statusQuery(),
    staleTime: 30_000,
    refetchInterval: 60_000, // react-query pauses the interval while the tab is hidden (refetchIntervalInBackground is false)
    refetchOnWindowFocus: true,
  })
  const failed = q.isError
  return (
    <div className="mx-auto max-w-[1240px] px-5 pt-28 pb-16 sm:px-8 sm:pt-32">
      <Headline data={q.data} failed={failed} updatedAt={q.dataUpdatedAt} onCheck={() => q.refetch()} />
      {failed && <RequestId error={q.error} className="mt-3" />}
      <Components data={q.data} failed={failed} />
      <ArchiveBlock data={q.data} />
      <Freshness data={q.data} />
      <Incidents data={q.data} />
      <Operators data={q.data} />
    </div>
  )
}
