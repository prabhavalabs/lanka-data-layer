// A person's page: the public offices they have held, from the gazettes, and nothing else (design spec 2, section 1.6).
// Reached through an office, never through a search. Not indexed by search engines until the owner decides otherwise.
import { useQuery } from '@tanstack/react-query'
import { ChevronRight } from 'lucide-react'
import { useEffect } from 'react'
import { useTranslation } from 'react-i18next'
import { Link, useParams } from 'react-router'
import { personQuery } from '@/api/civic'
import { ApiProblem } from '@/api/http'
import { SampleMark } from '@/components/common/bits'
import { Button } from '@/components/ui/button'
import { Skeleton } from '@/components/ui/skeleton'
import { StateBox } from '@/features/government/shared'
import { TODAY } from '@/features/government/state'
import { AboutPerson } from '@/features/people/AboutPerson'
import { OfficeLedger } from '@/features/people/OfficeLedger'
import { PersonHeader } from '@/features/people/PersonHeader'
import { PlaceOffices } from '@/features/people/PlaceOffices'
import { useLang } from '@/i18n'
import { RequestId } from '@/components/common/RequestId'

function PersonSkeleton() {
  const { t } = useTranslation('people')
  return (
    <div className="mt-8 flex flex-col gap-10" aria-busy aria-label={t('loading')}>
      <div className="flex items-start gap-4 sm:gap-6">
        <Skeleton className="size-14 shrink-0 rounded-full sm:size-24" />
        <div className="flex flex-1 flex-col gap-3">
          <Skeleton className="h-9 w-[min(420px,80%)]" />
          <Skeleton className="h-5 w-[min(560px,95%)]" />
          <Skeleton className="h-4 w-[min(240px,60%)]" />
        </div>
      </div>
      <div className="flex flex-col gap-3">
        {[0, 1, 2, 3, 4].map((i) => (
          <Skeleton key={i} className="h-28 w-full" />
        ))}
      </div>
    </div>
  )
}

export default function PersonPage() {
  const { key } = useParams()
  const { t } = useTranslation('people')
  const lang = useLang()
  const q = useQuery(personQuery(key ?? null))
  const person = q.data?.data

  // search engines: not yet (open question for the owner)
  useEffect(() => {
    const meta = document.createElement('meta')
    meta.name = 'robots'
    meta.content = 'noindex'
    document.head.appendChild(meta)
    return () => meta.remove()
  }, [])
  useEffect(() => {
    if (!person) return
    const before = document.title
    document.title = t('person.docTitle', { name: person.name })
    return () => {
      document.title = before
    }
    // the language switch rewrites the title itself: set ours again after it
  }, [person, t, lang])

  const notFound = q.error instanceof ApiProblem && q.error.status === 404

  return (
    <article className="mx-auto max-w-[1240px] px-5 pt-28 pb-24 sm:px-8 sm:pt-32">
      <nav aria-label={t('person.breadcrumb')} className="flex flex-wrap items-center gap-1.5 font-mono text-[12px] text-ink3">
        <Link to="/government" className="hover:text-ink">
          {t('person.government')}
        </Link>
        <ChevronRight className="size-3" aria-hidden />
        <span className="text-ink2" aria-current="page">
          {t('person.people')}
        </span>
        {q.data?.sample && <SampleMark title={t('person.sample')} className="ml-2" />}
      </nav>

      {q.isPending ? (
        <PersonSkeleton />
      ) : notFound ? (
        <div className="mt-8">
          <StateBox title={t('person.notFound.title')}>
            <p>{t('person.notFound.body')}</p>
            <div className="mt-3">
              <Button variant="outline" size="sm" asChild>
                <Link to="/government">{t('person.notFound.go')}</Link>
              </Button>
            </div>
          </StateBox>
        </div>
      ) : q.isError || !person ? (
        <div className="mt-8">
          <StateBox title={t('person.failure.title')} tone="bad">
            <p>{q.error instanceof Error ? q.error.message : t('person.failure.fallback')}</p>
            <RequestId error={q.error} className="mt-2" />
            <Button variant="outline" size="sm" className="mt-3" onClick={() => void q.refetch()}>
              {t('tryAgain')}
            </Button>
          </StateBox>
        </div>
      ) : (
        <div className="mt-8 flex flex-col gap-10">
          <PersonHeader person={person} />
          <OfficeLedger person={person} today={TODAY} />
          <PlaceOffices person={person} today={TODAY} />
          <AboutPerson person={person} />
        </div>
      )}
    </article>
  )
}
