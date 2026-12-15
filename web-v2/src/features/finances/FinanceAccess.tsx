import { useQuery } from '@tanstack/react-query'
import { ArrowUpRight, Check, Copy } from 'lucide-react'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { financeIndicators } from '@/api/finance'
import { absoluteApiUrl } from '@/api/http'
import { Button } from '@/components/ui/button'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { useCopy } from '@/lib/hooks'
import { ChartSkeleton, ErrorBox } from './parts'

/** Mounted only while the data panel is open. The REST link and tool arguments select identical series. */
export function FinanceAccess() {
  const { t } = useTranslation('finances')
  const common = useTranslation('common')
  const [selected, setSelected] = useState('')
  const [copied, copy] = useCopy()
  const query = useQuery(financeIndicators)
  if (query.isPending) return <ChartSkeleton h="h-48" />
  if (query.isError || !query.data.length) return <ErrorBox error={query.error} retry={query.refetch} />

  const id = query.data.includes(selected) ? selected : query.data[0]
  const url = absoluteApiUrl(`/v2/indicators/${encodeURIComponent(id)}/series?geo=LK&include=printed_label`)
  const args = JSON.stringify({ indicator_id: id, geo: 'LK', include: 'printed_label', limit: 400, offset: 0 }, null, 2)
  return (
    <div className="surface mt-3 grid min-w-0 gap-3 p-4 text-[13px]">
      <div className="flex flex-wrap items-center gap-2">
        <Select value={id} onValueChange={setSelected}>
          <SelectTrigger aria-label={t('access.series')} className="min-w-0 font-mono sm:w-80"><SelectValue /></SelectTrigger>
          <SelectContent className="max-w-[calc(100vw-2rem)]">
            {query.data.map(key => <SelectItem key={key} value={key} className="font-mono text-xs [overflow-wrap:anywhere]">{key}</SelectItem>)}
          </SelectContent>
        </Select>
        <Button asChild size="sm" variant="outline">
          <a href={url} target="_blank" rel="noopener noreferrer">REST API · JSON <ArrowUpRight className="size-3.5" aria-hidden /></a>
        </Button>
      </div>
      <p className="text-ink2 [overflow-wrap:anywhere]">MCP · <code className="select-all">{absoluteApiUrl('/mcp')}</code></p>
      <div className="rounded-lg bg-bg3 px-3 py-2">
        <div className="flex flex-wrap items-center justify-between gap-1">
          <code className="font-medium">query_indicator</code>
          <Button size="sm" variant="ghost" onClick={() => copy(args)}>
            {copied ? <Check className="size-3.5" aria-hidden /> : <Copy className="size-3.5" aria-hidden />}
            {copied ? common.t('copied') : common.t('copy')}
          </Button>
        </div>
        <pre className="select-all text-xs whitespace-pre-wrap text-ink2 [overflow-wrap:anywhere]">{args}</pre>
      </div>
      <p className="leading-relaxed text-ink2 [overflow-wrap:anywhere]">{t('access.help')}</p>
    </div>
  )
}
