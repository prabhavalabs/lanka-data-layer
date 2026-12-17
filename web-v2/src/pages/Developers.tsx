import { ArrowRight, ArrowUpRight, Bot, Braces, Download, OctagonAlert, Terminal } from 'lucide-react'
import { ScrollArea } from '@/components/ui/scroll-area'
import { Table, TableHeader, TableBody, TableRow, TableHead, TableCell } from '@/components/ui/table'
import { Fragment, type ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import { Link } from 'react-router'
import { apiUrl } from '@/api/http'
import { Eyebrow, Reveal } from '@/components/common/bits'
import { CodeBlock } from '@/components/common/CodeBlock'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { ApiReference } from '@/features/developers/ApiReference'
import { PROBLEM_EXAMPLE } from '@/features/developers/problem'
import { McpConnect } from '@/features/mcp/McpConnect'
import { BULK_LAYOUT, CLI_COMMANDS, CLI_INSTALL, CLI_SESSION, DATA_COLUMNS, DUCKDB, MCP_CALL, MCP_ENDPOINT, MCP_RESULT, REST_BASE, REST_REQUEST, REST_RESPONSE } from '@/lib/snippets'
import { cn } from '@/lib/utils'

const NAV = [
  { id: 'rest', Icon: Braces },
  { id: 'mcp', Icon: Bot },
  { id: 'cli', Icon: Terminal },
  { id: 'bulk', Icon: Download },
] as const

const CONTRACT = ['data', 'meta', 'links', 'errors'] as const

function Part({ id, n, title, lead, children }: { id: string; n: string; title: string; lead: ReactNode; children: ReactNode }) {
  const { t } = useTranslation('developers')
  return (
    <section id={id} className="scroll-mt-28 border-t border-line py-16 sm:py-20">
      <Reveal className="grid grid-cols-1 gap-6 lg:grid-cols-[1fr_1.4fr] lg:gap-14">
        <div>
          <Eyebrow n={n}>{id === 'bulk' ? t('eyebrowBulk') : id}</Eyebrow>
          <h2 className="t-h2 mt-4">{title}</h2>
        </div>
        <p className="t-lead max-w-[58ch] lg:pt-9">{lead}</p>
      </Reveal>
      <div className="mt-10">{children}</div>
    </section>
  )
}

function RefTable({ head, rows }: { head: string[]; rows: ReactNode[][] }) {
  return (
    <ScrollArea axis="horizontal" className="rounded-xl border border-line bg-bg2">
      <Table className="w-full min-w-[560px] border-collapse text-left text-[13.5px]">
        <TableHeader>
          <TableRow className="border-b border-line">
            {head.map((h) => (
              <TableHead key={h} className="px-4 py-2.5 font-mono text-[11px] font-normal text-ink3">
                {h}
              </TableHead>
            ))}
          </TableRow>
        </TableHeader>
        <TableBody>
          {rows.map((r, i) => (
            <TableRow key={i} className="border-b border-line align-top last:border-0">
              {r.map((c, j) => (
                <TableCell key={j} className={cn('px-4 py-2.5', j === r.length - 1 ? 'text-ink2' : 'whitespace-nowrap')}>
                  {c}
                </TableCell>
              ))}
            </TableRow>
          ))}
        </TableBody>
      </Table>
    </ScrollArea>
  )
}

/** A link out of the page (the API's own documents), styled as a quiet button. */
function OutLink({ href, children }: { href: string; children: ReactNode }) {
  return (
    <a href={href} className="pressable inline-flex h-9 items-center gap-1.5 rounded-lg border border-line2 bg-bg2 px-3 text-[13px] font-medium text-ink2 hover:border-ink3 hover:text-ink">
      {children}
      <ArrowUpRight className="size-3.5" />
    </a>
  )
}

export default function Developers() {
  const { t } = useTranslation('developers')
  return (
    <div className="mx-auto max-w-[1240px] px-5 pt-28 pb-10 sm:px-8 sm:pt-32">
      <header className="grid grid-cols-1 gap-10 pb-14 lg:grid-cols-[1.15fr_1fr] lg:items-end">
        <div>
          <Eyebrow>{t('header.eyebrow')}</Eyebrow>
          <h1 className="t-h1 mt-5">{t('header.title')}</h1>
          <p className="t-lead mt-5 max-w-[54ch]">{t('header.lead')}</p>
          <div className="mt-7 flex flex-wrap gap-2">
            {NAV.map(({ id, Icon }) => (
              <Button asChild key={id} variant="inline">
                <a href={`#${id}`} className="pressable inline-flex h-9 items-center gap-2 rounded-lg border border-line2 bg-bg2 px-3 text-[13px] font-medium text-ink2 hover:border-ink3 hover:text-ink">
                  <Icon className="size-3.5" />
                  {t(`nav.${id}`)}
                </a>
              </Button>
            ))}
            <Link to="/developers/errors" className="pressable inline-flex h-9 items-center gap-2 rounded-lg border border-line2 bg-bg2 px-3 text-[13px] font-medium text-ink2 hover:border-ink3 hover:text-ink">
              <OctagonAlert className="size-3.5" />
              {t('nav.errors')}
            </Link>
          </div>
        </div>
        <dl className="grid grid-cols-2 gap-px overflow-hidden rounded-2xl border border-line bg-line">
          {[
            [t('header.baseUrl'), REST_BASE],
            [t('header.mcpEndpoint'), MCP_ENDPOINT],
            [t('header.rateLimit'), t('header.rateLimitValue')],
            [t('header.hosting'), t('header.hostingValue')],
          ].map(([k, v]) => (
            <div key={k} className="bg-bg2 p-4">
              <dt className="text-[12px] text-ink3">{k}</dt>
              {/* an address may wrap after a dot or a slash, never in the middle of a word; <wbr> adds no character to what is copied */}
              <dd className="mt-1.5 min-h-[3lh] font-mono text-[12.5px] leading-5 sm:min-h-[2lh] [overflow-wrap:anywhere] text-ink">
                {v.split(/(?<=[./])/).map((part, i) => (
                  <Fragment key={i}>
                    {i > 0 && <wbr />}
                    {part}
                  </Fragment>
                ))}
              </dd>
            </div>
          ))}
        </dl>
      </header>

      <Part id="rest" n="01" title={t('rest.title')} lead={t('rest.lead')}>
        <ul className="grid grid-cols-1 gap-3 sm:grid-cols-2 lg:grid-cols-4">
          {CONTRACT.map((k) => (
            <li key={k} className="surface p-4">
              <div className="font-mono text-[13px] font-medium text-ink">{t(`rest.contract.${k}.title`)}</div>
              <p className="mt-1.5 text-[13px] leading-relaxed text-ink2">{t(`rest.contract.${k}.body`)}</p>
            </li>
          ))}
        </ul>
        <div className="mt-4 flex flex-wrap gap-2">
          <OutLink href={apiUrl('/v2/openapi.json')}>{t('rest.openapi')}</OutLink>
          <OutLink href={apiUrl('/v2/docs')}>{t('rest.docs')}</OutLink>
          <OutLink href={apiUrl('/v2/llms.txt')}>{t('rest.llms')}</OutLink>
          <Link to="/developers/errors" className="pressable inline-flex h-9 items-center gap-1.5 rounded-lg border border-line2 bg-bg2 px-3 text-[13px] font-medium text-ink2 hover:border-ink3 hover:text-ink">
            {t('rest.errorCodes')} <ArrowRight className="size-3.5" />
          </Link>
        </div>
        {/* the two columns end level: the error example fills what the request leaves of the left column */}
        <div className="mt-6 grid grid-cols-1 gap-4 lg:grid-cols-[0.9fr_1.1fr]">
          <div className="flex min-w-0 flex-col gap-4">
            <CodeBlock title={t('rest.requestTitle')} code={REST_REQUEST} />
            <CodeBlock title={`${t('rest.errorTitle')} · 400 application/problem+json`} code={PROBLEM_EXAMPLE} lang="json" className="flex-1" />
          </div>
          <CodeBlock title="200 application/json" code={REST_RESPONSE} lang="json" />
        </div>
        <h3 className="t-h3 mt-12 mb-4">{t('rest.referenceTitle')}</h3>
        <ApiReference />
      </Part>

      <Part id="mcp" n="02" title={t('mcp.title')} lead={t('mcp.lead')}>
        <McpConnect />
        <div className="mt-4 grid grid-cols-1 gap-4 lg:grid-cols-2">
          <div className="flex min-w-0 flex-col gap-4">
            <CodeBlock title={t('mcp.callTitle')} code={MCP_CALL} lang="json" />
            <div className="surface flex-1 p-5">
              <p className="text-[13.5px] leading-relaxed text-ink2">{t('mcp.resultNote')}</p>
              <div className="mt-4 flex flex-wrap gap-2">
                {['readOnlyHint', 'idempotentHint', t('mcp.noDestructive'), t('mcp.cap')].map((label) => (
                  <Badge key={label} variant="mono">
                    {label}
                  </Badge>
                ))}
              </div>
            </div>
          </div>
          <CodeBlock title={t('mcp.resultTitle')} code={MCP_RESULT} lang="json" />
        </div>
      </Part>

      <Part id="cli" n="03" title={t('cli.title')} lead={t('cli.lead')}>
        <div className="grid grid-cols-1 gap-4 lg:grid-cols-[1.15fr_0.85fr]">
          <CodeBlock title="zsh" code={CLI_SESSION} />
          <div className="flex min-w-0 flex-col gap-4">
            <CodeBlock title={t('cli.installTitle')} code={CLI_INSTALL} />
            <div className="surface flex-1 p-5">
              <div className="t-num text-[34px] leading-none font-semibold tracking-[-0.04em]">{t('cli.speedValue')}</div>
              <div className="mt-2 text-[13.5px] text-ink2">{t('cli.speed')}</div>
            </div>
          </div>
        </div>
        <div className="mt-4">
          <RefTable head={[t('cli.commandHead'), t('cli.whatHead')]} rows={CLI_COMMANDS.map(([key, cmd]) => [<code key="c" className="text-[12.5px] text-ink">{cmd}</code>, t(`cli.what.${key}`)])} />
        </div>
      </Part>

      <Part id="bulk" n="04" title={t('bulk.title')} lead={t('bulk.lead')}>
        <div className="grid grid-cols-1 gap-4 lg:grid-cols-2">
          <div className="flex min-w-0 flex-col gap-4">
            <CodeBlock title="duckdb" code={DUCKDB} lang="sql" />
            <div className="surface flex-1 p-5">
              <div className="t-label">{t('bulk.columns')}</div>
              <p className="mt-2 font-mono text-[12.5px] leading-relaxed break-words text-ink">{DATA_COLUMNS.join(', ')}</p>
            </div>
          </div>
          <CodeBlock title={t('bulk.layoutTitle')} lang="text" code={BULK_LAYOUT} />
        </div>
        <p className="mt-4 max-w-[80ch] text-[13.5px] leading-relaxed text-ink2">{t('bulk.licence')}</p>
        <div className="mt-8 flex flex-wrap gap-2.5">
          <Button asChild>
            <Link to="/data">
              {t('bulk.browse')} <ArrowRight />
            </Link>
          </Button>
          <Button variant="outline" asChild>
            <Link to="/explore">{t('bulk.openMap')}</Link>
          </Button>
        </div>
      </Part>
    </div>
  )
}
