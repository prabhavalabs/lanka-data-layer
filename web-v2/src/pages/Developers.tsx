import { ScrollArea } from '@/components/ui/scroll-area'
import { Table, TableHeader, TableBody, TableRow, TableHead, TableCell } from '@/components/ui/table'
import { ArrowRight, Bot, Braces, Download, Terminal } from 'lucide-react'
import { Fragment, type ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import { Link } from 'react-router'
import { Eyebrow, Reveal } from '@/components/common/bits'
import { CodeBlock } from '@/components/common/CodeBlock'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { McpConnect } from '@/features/mcp/McpConnect'
import { CLI_COMMANDS, CLI_INSTALL, CLI_SESSION, REST_BASE, MCP_ENDPOINT, MCP_CALL, MCP_RESULT, REST_ENDPOINTS, REST_REQUEST, REST_RESPONSE } from '@/lib/snippets'
import { cn } from '@/lib/utils'

const NAV = [
  { id: 'rest', Icon: Braces },
  { id: 'mcp', Icon: Bot },
  { id: 'cli', Icon: Terminal },
  { id: 'bulk', Icon: Download },
] as const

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

const Method = ({ m }: { m: string }) => <span className={cn('inline-block w-10 font-mono text-[11px] font-medium', m === 'GET' ? 'text-ok' : 'text-warn')}>{m}</span>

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
          </div>
        </div>
        <dl className="grid grid-cols-2 gap-px overflow-hidden rounded-2xl border border-line bg-line">
          {[
            [t('header.baseUrl'), REST_BASE],
            [t('header.mcpEndpoint'), MCP_ENDPOINT],
            ['OpenAPI', REST_BASE + '/openapi.json'],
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
        <div className="grid grid-cols-1 gap-4 lg:grid-cols-[0.8fr_1.2fr]">
          <div className="space-y-4">
            <CodeBlock title={t('rest.requestTitle')} code={REST_REQUEST} />
            <Button asChild variant="outline"><a href={`${REST_BASE}/openapi.json`}>OpenAPI JSON <ArrowRight /></a></Button>
            <RefTable
              head={['', t('rest.endpointHead')]}
              rows={(Object.keys(REST_ENDPOINTS) as (keyof typeof REST_ENDPOINTS)[]).map(key => [
                <Method key="m" m="GET" />,
                <span key="p" className="whitespace-normal">
                  <code className="text-[12.5px] break-all text-ink">{REST_ENDPOINTS[key]}</code>
                  <span className="mt-0.5 block text-[12.5px] text-ink3">{t(`rest.purpose.${key}`)}</span>
                </span>,
              ])}
            />
          </div>
          <CodeBlock title="payload.series[0] · 20261214.2 · …" code={REST_RESPONSE} lang="json" className="self-start lg:sticky lg:top-24" />
        </div>
      </Part>

      <Part id="mcp" n="02" title={t('mcp.title')} lead={t('mcp.lead')}>
        <McpConnect />
        <div className="mt-4 grid grid-cols-1 gap-4 lg:grid-cols-2">
          <CodeBlock title="tools/call" code={MCP_CALL} lang="json" />
          <CodeBlock title="result.rows[0] · 20261214.2 · …" code={MCP_RESULT} lang="json" />
        </div>
        <div className="mt-4 flex flex-wrap gap-2">
          {['readOnlyHint', 'idempotentHint', t('mcp.noDestructive'), t('mcp.cap')].map((label) => (
            <Badge key={label} variant="mono">
              {label}
            </Badge>
          ))}
        </div>
      </Part>

      <Part id="cli" n="03" title={t('cli.title')} lead={t('cli.lead')}>
        <div className="grid grid-cols-1 gap-4 lg:grid-cols-[1.15fr_0.85fr]">
          <CodeBlock title="zsh" code={CLI_SESSION} />
          <div className="flex flex-col gap-4">
            <CodeBlock title={t('cli.installTitle')} code={CLI_INSTALL} />
          </div>
        </div>
        <div className="mt-4">
          <RefTable head={[t('cli.commandHead'), t('cli.whatHead')]} rows={(Object.keys(CLI_COMMANDS) as (keyof typeof CLI_COMMANDS)[]).map(key => [<code key="c" className="text-[12.5px] text-ink">{CLI_COMMANDS[key]}</code>, t(`cli.what.${key}`)])} />
        </div>
      </Part>

      <Part id="bulk" n="04" title={t('bulk.title')} lead={t('bulk.lead')}>
        <CodeBlock title="REST" code={`curl "${REST_BASE}/features/geonames-postal-codes?limit=100"
curl "${REST_BASE}/units?level=2&limit=100"`} />
        <CodeBlock className="mt-4" title="MCP · tools/call" lang="json" code={JSON.stringify({
          jsonrpc: '2.0', id: 2, method: 'tools/call',
          params: { name: 'read_public_data', arguments: { resource: 'features/{dataset}', params: { dataset: 'geonames-postal-codes', limit: '100' } } },
        }, null, 2)} />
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
