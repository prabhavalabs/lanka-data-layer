import { ArrowRight } from 'lucide-react'
import { useTranslation } from 'react-i18next'
import { Link, Navigate, useNavigate, useParams, useSearchParams } from 'react-router'
import { Business } from '@/features/ask/Business'
import { BuyOrRent } from '@/features/ask/BuyOrRent'
import { Compare } from '@/features/ask/Compare'
import { Connect } from '@/features/ask/Connect'
import { Inflation } from '@/features/ask/Inflation'
import { isMeasure, TOPICS, type Measure, type Topic } from '@/features/ask/questions'

const TITLES = { 'buy-or-rent': 'buy_or_rent', 'inflation-2027': 'inflation_2027', 'business-ideas': 'business_ideas', compare: 'compare' } as const
const isTopic = (v: string | undefined): v is Topic => !!v && (TOPICS as readonly string[]).includes(v)
const compareTo = (a: Measure, b: Measure) => `/ask/compare?a=${a}&b=${b}`

/** The questions answered here, and where. */
const READY = [
  ['buy', '/ask/buy-or-rent'],
  ['business', '/ask/business-ideas'],
  ['inflation', '/ask/inflation-2027'],
  ['potato', compareTo('food.potatoes_local', 'cpi.total')],
  ['dollar', compareTo('fx.USD', 'cpi.food')],
  ['land', compareTo('home.lands', 'rate.awnlr')],
] as const

/** /ask: ready answers from the figures we hold, and how to connect an assistant for any other question; /ask/:topic is one answer. */
export default function Ask() {
  const { t } = useTranslation('ask')
  const navigate = useNavigate()
  const { topic } = useParams()
  const [params] = useSearchParams()
  if (topic !== undefined && !isTopic(topic)) return <Navigate to="/ask" replace />
  const a = params.get('a')
  const b = params.get('b')
  const [first, second]: [Measure, Measure] = [isMeasure(a) ? a : 'food.potatoes_local', isMeasure(b) ? b : 'cpi.total']
  return (
    <div className="mx-auto max-w-[1240px] px-5 pt-28 pb-16 sm:px-8 sm:pt-32">
      <header className="max-w-[72ch]">
        <p className="t-label">{topic ? <Link to="/ask" className="link-draw">{t('page.eyebrow')}</Link> : t('page.eyebrow')}</p>
        <h1 className="t-h1 mt-2">{topic ? t(`topic.${TITLES[topic]}`) : t('page.title')}</h1>
        {!topic && <p className="t-lead mt-3">{t('page.lead')}</p>}
      </header>
      {!topic ? (
        <>
          <ul className="mt-8 grid grid-cols-1 gap-3 sm:grid-cols-2 lg:grid-cols-3">
            {READY.map(([id, to]) => (
              <li key={id}>
                <Link to={to} className="surface pressable flex h-full min-h-[132px] flex-col items-start justify-between gap-3 p-4 sm:p-5">
                  <span className="text-[16px] leading-snug font-medium text-ink">{t(`example.${id}`)}</span>
                  <span className="flex items-center gap-1.5 text-[13px] text-ink2">{t(`exampleSub.${id}`)}<ArrowRight className="size-3.5 shrink-0" aria-hidden /></span>
                </Link>
              </li>
            ))}
          </ul>
          <Connect />
        </>
      ) : topic === 'buy-or-rent' ? (
        <BuyOrRent />
      ) : topic === 'inflation-2027' ? (
        <Inflation />
      ) : topic === 'business-ideas' ? (
        <Business />
      ) : (
        <Compare a={first} b={second} set={(x, y) => navigate(compareTo(x, y), { replace: true, preventScrollReset: true })} />
      )}
      {topic && (
        <p className="mt-10 max-w-[72ch] text-[14px] leading-relaxed text-ink2">
          {t('page.other')} <Link to="/ask#ask-connect" className="link-draw font-medium text-ink">{t('page.assistant')}</Link>
        </p>
      )}
    </div>
  )
}
