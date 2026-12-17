// Connect an AI client to the MCP server: the endpoint and what it speaks, one row per client with the
// one action that connects it (a link that installs it, or the command or config to copy), a live
// handshake, and the tools the server actually registers.
import { useQuery } from '@tanstack/react-query'
import { Check, ChevronDown, Copy, ExternalLink, Loader2, PlugZap } from 'lucide-react'
import { useMemo, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { clientSetups, handshake, mcpEndpoint, mcpInfoQuery, type ClientSetup, type Handshake } from '@/api/mcp'
import { CodeBlock } from '@/components/common/CodeBlock'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { fmtInt } from '@/lib/format'
import { useCopy } from '@/lib/hooks'
import { cn } from '@/lib/utils'
import { SwapLabel } from '@/components/common/bits'

const LOCAL = /^https?:\/\/(127\.|localhost|0\.0\.0\.0|\[::1\])/
// the clients whose one-line hint and (for three of them) name are prose; any other client the server adds shows the English text from src/api/mcp.ts
const HINT_IDS = ['claude-code', 'codex', 'cursor', 'vscode', 'gemini', 'claude-ai', 'windsurf', 'json', 'stdio'] as const
const NAME_IDS = ['claude-ai', 'json', 'stdio'] as const
const isOneOf = <T extends string>(list: readonly T[], id: string): id is T => (list as readonly string[]).includes(id)

/** `compact`: the dialog in the map workspace (no tool table, tighter rows). */
export function McpConnect({ compact = false }: { compact?: boolean }) {
  const { t } = useTranslation('developers')
  const info = useQuery(mcpInfoQuery())
  const url = mcpEndpoint(info.data)
  const local = LOCAL.test(url)
  const stdioCommand = info.data?.stdio_command ?? 'lanka mcp'
  const setups = useMemo(() => clientSetups(url, stdioCommand), [url, stdioCommand])
  // the server lists them oldest first; newest first reads better, and is what a client asks for
  const versions = [...(info.data?.protocol_versions ?? [])].reverse()
  const [test, setTest] = useState<Handshake | 'running' | null>(null)
  const [urlCopied, copyUrl] = useCopy()

  return (
    <div className="space-y-4">
      {/* the endpoint and what it speaks */}
      <div className="rounded-xl border border-line bg-bg2">
        <div className="flex flex-wrap items-center gap-2 border-b border-line px-4 py-3">
          <span className="text-[12px] text-ink3">{t('connect.endpoint')}</span>
          <code className="min-w-0 flex-1 truncate font-mono text-[12.5px] text-ink">{url}</code>
          <Button variant="outline" size="sm" onClick={() => copyUrl(url)} className="h-7 gap-1.5 px-2 text-[12px] max-md:h-9">
            {urlCopied ? <Check /> : <Copy />}
            {urlCopied ? t('connect.copied') : t('connect.copy')}
          </Button>
          <Button
            variant="outline"
            size="sm"
            disabled={test === 'running'}
            onClick={async () => {
              setTest('running')
              setTest(await handshake(url, versions[0] ?? '2025-06-18'))
            }}
            className="h-7 gap-1.5 px-2 text-[12px] max-md:h-9"
          >
            {test === 'running' ? <Loader2 className="animate-spin" /> : <PlugZap />}
            {t('connect.test')}
          </Button>
        </div>
        <div className="flex flex-wrap items-center gap-x-4 gap-y-2 px-4 py-2.5 text-[12px] text-ink3">
          <span className="flex items-center gap-1.5">
            {t('connect.transports')}
            {(info.data?.transports ?? ['streamable-http', 'stdio']).map((transport) => (
              <Badge key={transport} variant="mono">
                {transport}
              </Badge>
            ))}
          </span>
          <span className="flex flex-wrap items-center gap-1.5">
            {t('connect.protocol')}
            {versions.length ? (
              versions.map((v, i) => (
                <Badge key={v} variant={i === 0 ? 'neutral' : 'mono'} title={i === 0 ? t('connect.latest') : t('connect.alsoNegotiated')}>
                  {v}
                </Badge>
              ))
            ) : (
              <span>{info.isLoading ? t('connect.checking') : t('connect.unknownProtocol')}</span>
            )}
          </span>
          {info.data && (
            <span>
              {t('connect.tools', { count: info.data.tools.length, version: info.data.version })}
            </span>
          )}
        </div>
        {test && test !== 'running' && (
          <p role="status" className={cn('border-t border-line px-4 py-2 text-[12.5px]', test.ok ? 'text-ok' : 'text-bad')}>
            {test.ok ? t('connect.connected', { server: test.server, version: test.version, protocol: test.protocolVersion, ms: fmtInt(test.ms) }) : t('connect.failed', { error: test.error })}
          </p>
        )}
        {local && (
          <p className="border-t border-line px-4 py-2 text-[12px] leading-[1.5] text-ink3">
            {t('connect.local')}
          </p>
        )}
      </div>

      {/* one row per client */}
      <div className="overflow-hidden rounded-xl border border-line" role="table" aria-label={t('connect.tableLabel')}>
        <div role="row" className="grid grid-cols-[minmax(0,1fr)_auto] gap-3 border-b border-line bg-bg3/50 px-4 py-2 text-[11.5px] font-medium tracking-[0.04em] text-ink3 uppercase">
          <span role="columnheader">{t('connect.client')}</span>
          <span role="columnheader">{t('connect.connect')}</span>
        </div>
        {setups.map((s) => (
          <ClientRow key={s.id} s={s} compact={compact} disabled={!!s.needsPublic && local} stdio={stdioCommand} />
        ))}
      </div>

      {/* the tools, as the server registers them */}
      {!compact && info.data && (
        <div className="overflow-hidden rounded-xl border border-line">
          <div className="hidden sm:grid sm:grid-cols-[minmax(140px,0.4fr)_1fr_auto] gap-3 border-b border-line bg-bg3/50 px-4 py-2 text-[11.5px] font-medium tracking-[0.04em] text-ink3 uppercase">
            <span>{t('connect.tool')}</span>
            <span>{t('connect.whatItDoes')}</span>
            <span />
          </div>
          {info.data.tools.map((tool) => (
            <div key={tool.name} className="grid grid-cols-1 justify-items-start sm:grid-cols-[minmax(140px,0.4fr)_1fr_auto] items-start gap-3 border-b border-line px-4 py-2.5 last:border-0">
              <code className="font-mono text-[12.5px] break-all text-ink">{tool.name}</code>
              <span className="text-[12.5px] leading-[1.5] text-ink2">{tool.description}</span>
              <Badge variant={tool.read_only ? 'mono' : 'warn'}>{tool.read_only ? t('connect.readOnly') : t('connect.createsLink')}</Badge>
            </div>
          ))}
        </div>
      )}
    </div>
  )
}

function ClientRow({ s, compact, disabled, stdio }: { s: ClientSetup; compact: boolean; disabled: boolean; stdio: string }) {
  const { t } = useTranslation('developers')
  const [copied, copy] = useCopy()
  const name = isOneOf(NAME_IDS, s.id) ? t(`connect.name.${s.id}`) : s.name
  const where = isOneOf(HINT_IDS, s.id) ? t(`connect.where.${s.id}`, { command: stdio }) : s.where
  const [open, setOpen] = useState(false)
  return (
    <div role="row" className="border-b border-line last:border-0">
      <div className={cn('grid grid-cols-1 sm:grid-cols-[minmax(0,1fr)_auto] items-center gap-3 px-4', compact ? 'py-2' : 'py-2.5')}>
        <div role="cell" className="min-w-0">
          <Button variant="inline" type="button" onClick={() => setOpen((o) => !o)} aria-expanded={open} className="group flex min-w-0 max-w-full items-center gap-1.5 text-left">
            <span className="truncate text-[13px] font-medium text-ink">{name}</span>
            <ChevronDown className={cn('size-3.5 shrink-0 text-ink3 transition-transform duration-150', open && 'rotate-180')} />
          </Button>
          <span className="block truncate text-[12px] text-ink3">{disabled ? t('connect.needsPublic') : where}</span>
        </div>
        <div role="cell" className="flex min-w-0 flex-wrap items-center gap-1.5">
          {s.href && (
            <Button asChild size="sm" variant="primary" className={cn('h-7 gap-1.5 px-2.5 text-[12px] max-md:h-9', disabled && 'pointer-events-none opacity-50')}>
              <a href={s.href}>
                <ExternalLink />
                {t('connect.addTo', { name })}
              </a>
            </Button>
          )}
          <Button size="sm" variant={s.href ? 'outline' : 'primary'} disabled={disabled} onClick={() => copy(s.copy)} className="h-7 min-w-[118px] gap-1.5 px-2.5 text-[12px] max-md:h-9">
            {copied ? <Check /> : <Copy />}
            <SwapLabel on={copied} off={s.kind === 'command' ? t('connect.copyCommand') : s.kind === 'url' ? t('connect.copyUrl') : t('connect.copyConfig')} onLabel={t('connect.copied')} />
          </Button>
        </div>
      </div>
      {open && (
        <div className="px-4 pb-3">
          <CodeBlock code={s.copy} lang={s.lang} />
        </div>
      )}
    </div>
  )
}
