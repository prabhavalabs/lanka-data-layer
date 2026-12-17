// /developers/errors: every problem code the API can send, one anchor each (`#unknown_parameter` …), because every
// problem document's `type` points here. The list is generated from the OpenAPI document's `ProblemCode` enum; the
// words are this site's (developers:problem.<code>).
import { ArrowLeft } from 'lucide-react'
import { useTranslation } from 'react-i18next'
import { Link } from 'react-router'
import { Eyebrow } from '@/components/common/bits'
import { CodeBlock } from '@/components/common/CodeBlock'
import { PROBLEMS } from '@/data/api-problems.generated'
import { PROBLEM_EXAMPLE, PROBLEM_FIELDS } from '@/features/developers/problem'

export default function DeveloperErrors() {
  const { t } = useTranslation('developers')
  const codes = PROBLEMS
  return (
    <div className="mx-auto max-w-[1240px] px-5 pt-28 pb-16 sm:px-8 sm:pt-32">
      <Link to="/developers" className="link-draw inline-flex items-center gap-1.5 text-[13px] text-ink2 hover:text-ink">
        <ArrowLeft className="size-3.5" /> {t('errors.back')}
      </Link>
      <header className="mt-6 max-w-[72ch]">
        <Eyebrow>{t('errors.eyebrow')}</Eyebrow>
        <h1 className="t-h1 mt-5">{t('errors.title')}</h1>
        <p className="t-lead mt-5">{t('errors.lead')}</p>
      </header>

      {/* the example and the members it has: two columns that end level (the code block stretches to the list) */}
      <div className="mt-10 grid grid-cols-1 gap-4 lg:grid-cols-2">
        <CodeBlock title={`${t('errors.exampleTitle')} · application/problem+json`} code={PROBLEM_EXAMPLE} lang="json" />
        <section aria-labelledby="problem-members" className="surface p-5">
          <h2 id="problem-members" className="t-label">
            {t('errors.fieldsTitle')}
          </h2>
          <dl className="mt-3 divide-y divide-line">
            {PROBLEM_FIELDS.map((f) => (
              <div key={f} className="grid grid-cols-[110px_1fr] gap-3 py-2.5">
                <dt className="font-mono text-[12.5px] text-ink">{f}</dt>
                <dd className="text-[13px] leading-relaxed text-ink2">{t(`errors.fields.${f}`)}</dd>
              </div>
            ))}
          </dl>
        </section>
      </div>

      <section aria-labelledby="codes" className="mt-14">
        <h2 id="codes" className="t-h2">
          {t('errors.codesTitle')}
        </h2>
        <p className="mt-2 text-[13px] text-ink3">{t('errors.codesLead', { count: codes.length })}</p>
        <ul className="mt-6 divide-y divide-line border-y border-line">
          {codes.map(({ code, status }) => (
            <li key={code} id={code} className="grid scroll-mt-28 grid-cols-1 gap-x-8 gap-y-1.5 py-5 target:bg-bg2 sm:grid-cols-[260px_1fr]">
              <div>
                <a href={`#${code}`} className="font-mono text-[14px] font-medium text-ink hover:underline">
                  {code}
                </a>
                {status !== null && <div className="t-num mt-1 font-mono text-[12px] text-ink3">{t('errors.statusHead', { status })}</div>}
              </div>
              <div>
                <div className="text-[14.5px] font-semibold text-ink">{t(`problem.${code}.title`, { defaultValue: code })}</div>
                <p className="mt-1 max-w-[72ch] text-[13.5px] leading-relaxed text-ink2">{t(`problem.${code}.body`, { defaultValue: '' })}</p>
              </div>
            </li>
          ))}
        </ul>
      </section>
    </div>
  )
}
