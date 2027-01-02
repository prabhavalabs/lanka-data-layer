import { ArrowRight, Search } from 'lucide-react'
import { useState, type FormEvent } from 'react'
import { useTranslation } from 'react-i18next'
import { Link, Navigate, useNavigate, useParams, useSearchParams } from 'react-router'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Business } from '@/features/ask/Business'
import { BuyOrRent } from '@/features/ask/BuyOrRent'
import { Compare } from '@/features/ask/Compare'
import { Inflation } from '@/features/ask/Inflation'
import { find, isMeasure, TOPICS, type Measure, type Topic } from '@/features/ask/questions'

const EXAMPLES = ['buy', 'business', 'inflation', 'potato', 'dollar', 'land'] as const
const TITLES = { 'buy-or-rent': 'buy_or_rent', 'inflation-2027': 'inflation_2027', 'business-ideas': 'business_ideas', compare: 'compare' } as const
const isTopic = (v: string | undefined): v is Topic => !!v && (TOPICS as readonly string[]).includes(v)
const compareTo = (a: Measure, b: Measure) => `/ask/compare?a=${a}&b=${b}`

/** /ask: a question in plain words, answered from the figures we hold; /ask/:topic is one answer. */
export default function Ask() {
  const { t } = useTranslation('ask')
  const navigate = useNavigate()
  const { topic } = useParams()
  const [params] = useSearchParams()
  const [text, setText] = useState('')
  const [missed, setMissed] = useState<string | null>(null)
  if (topic !== undefined && !isTopic(topic)) return <Navigate to="/ask" replace />
  const ask = (q: string) => {
    const found = find(q)
    setMissed(found || !q.trim() ? null : q.trim())
    if (found) navigate(found.topic === 'compare' ? compareTo(found.a, found.b) : `/ask/${found.topic}`)
  }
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
      <form
        role="search"
        className="mt-6 flex max-w-[760px] gap-2"
        onSubmit={(e: FormEvent) => {
          e.preventDefault()
          ask(text)
        }}
      >
        <Input value={text} onChange={(e) => setText(e.target.value)} maxLength={300} aria-label={t('page.label')} placeholder={t('page.placeholder')} className="h-11 text-[16px] md:text-[16px]" />
        <Button type="submit" className="h-11 shrink-0 gap-2 px-4"><Search className="size-4" aria-hidden />{t('page.ask')}</Button>
      </form>
      {missed && (
        <p role="status" className="mt-3 max-w-[760px] rounded-lg border border-warn/35 bg-warn-soft px-3.5 py-2.5 text-[13.5px] leading-relaxed text-ink">
          {t('page.missed', { q: missed })} <Link to="/developers#mcp" className="link-draw font-medium">{t('page.assistant')}</Link>
        </p>
      )}
      {!topic ? (
        <>
          <h2 className="mt-10 text-[15px] font-semibold text-ink">{t('page.try')}</h2>
          <ul className="mt-3 grid grid-cols-1 gap-3 sm:grid-cols-2 lg:grid-cols-3">
            {EXAMPLES.map((e) => (
              <li key={e}>
                <Button variant="inline" onClick={() => ask(t(`example.${e}`))} className="surface pressable flex h-full min-h-[132px] w-full flex-col items-start justify-between gap-3 p-4 text-left whitespace-normal sm:p-5">
                  <span className="text-[16px] leading-snug font-medium text-ink">{t(`example.${e}`)}</span>
                  <span className="flex items-center gap-1.5 text-[13px] text-ink2">{t(`exampleSub.${e}`)}<ArrowRight className="size-3.5 shrink-0" aria-hidden /></span>
                </Button>
              </li>
            ))}
          </ul>
          <p className="mt-8 max-w-[72ch] text-[14px] leading-relaxed text-ink2">{t('page.how')}</p>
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
    </div>
  )
}
