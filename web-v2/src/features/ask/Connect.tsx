import { ArrowRight, Check, Copy } from 'lucide-react'
import type { ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import { Link } from 'react-router'
import { CodeBlock } from '@/components/common/CodeBlock'
import { Button } from '@/components/ui/button'
import { useCopy } from '@/lib/hooks'
import { CLI_INSTALL, CLI_QUESTION, MCP_ENDPOINT } from '@/lib/snippets'

const QUESTIONS = ['price', 'home', 'place'] as const

function CopyRow({ text, label, mono }: { text: string; label: string; mono?: boolean }) {
  const [copied, copy] = useCopy()
  return (
    <div className="flex items-center gap-2 rounded-lg border border-line bg-bg2 py-1.5 pr-1.5 pl-3">
      <span className={mono ? 'min-w-0 flex-1 font-mono text-[13px] [overflow-wrap:anywhere] text-ink' : 'min-w-0 flex-1 text-[14px] leading-snug text-ink'}>{text}</span>
      <Button variant="ghost" size="sm" onClick={() => copy(text)} aria-label={label} title={label} className="size-8 shrink-0 p-0 max-md:size-10">
        {copied ? <Check className="size-4 text-ok" /> : <Copy className="size-4" />}
      </Button>
    </div>
  )
}

const Step = ({ n, children }: { n: number; children: ReactNode }) => (
  <li className="flex gap-3">
    <span aria-hidden className="t-num mt-px grid size-6 shrink-0 place-items-center rounded-full border border-line2 text-[12.5px] text-ink2">{n}</span>
    <div className="min-w-0 flex-1 space-y-2.5 text-[14px] leading-relaxed text-ink2">{children}</div>
  </li>
)
const More = ({ to, children }: { to: string; children: ReactNode }) => (
  <Link to={to} className="link-draw mt-auto inline-flex items-center gap-1.5 self-start pt-5 text-[14px] font-medium text-ink">{children}<ArrowRight className="size-3.5" aria-hidden /></Link>
)

/** For every question the page has no answer to: the reader's own AI assistant or terminal, on our data. */
export function Connect() {
  const { t } = useTranslation('ask')
  return (
    <section aria-labelledby="ask-connect" className="mt-14">
      <h2 id="ask-connect" className="t-h2">{t('connect.title')}</h2>
      <p className="t-lead mt-3 max-w-[72ch]">{t('connect.lead')}</p>
      <div className="mt-6 grid grid-cols-1 gap-4 lg:grid-cols-2">
        <div className="surface flex min-w-0 flex-col p-5 sm:p-6">
          <h3 className="text-[16px] font-semibold text-ink">{t('connect.assistant.title')}</h3>
          <ol className="mt-4 space-y-5">
            <Step n={1}>
              <p>{t('connect.assistant.address')}</p>
              <CopyRow text={MCP_ENDPOINT} label={t('connect.copyAddress')} mono />
            </Step>
            <Step n={2}>
              <p>{t('connect.assistant.ask')}</p>
              {QUESTIONS.map((q) => <CopyRow key={q} text={t(`connect.question.${q}`)} label={t('connect.copyQuestion')} />)}
            </Step>
          </ol>
          <More to="/developers#mcp">{t('connect.assistant.more')}</More>
        </div>
        <div className="surface flex min-w-0 flex-col p-5 sm:p-6">
          <h3 className="text-[16px] font-semibold text-ink">{t('connect.terminal.title')}</h3>
          <ol className="mt-4 space-y-5">
            <Step n={1}>
              <p>{t('connect.terminal.install')}</p>
              <CodeBlock title="sh" code={CLI_INSTALL} />
            </Step>
            <Step n={2}>
              <p>{t('connect.terminal.use')}</p>
              <CodeBlock title="lanka" code={CLI_QUESTION} />
            </Step>
          </ol>
          <More to="/developers#cli">{t('connect.terminal.more')}</More>
        </div>
      </div>
    </section>
  )
}
