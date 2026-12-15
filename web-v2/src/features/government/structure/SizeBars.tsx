import { Table, TableHeader, TableBody, TableRow, TableHead, TableCell } from '@/components/ui/table'
import { Button } from '@/components/ui/button'
// Ministries as ranked bars: the phone's Sizes view, the "Show as a list" on desktop, and the table a screen reader reads. One row per ministry.
import { useTranslation } from 'react-i18next'
import { KINDS, shortOf, type EntityKind, type StructurePortfolio } from '@/api/civic'
import { useTheme, type Theme } from '@/lib/hooks'
import { fmtInt } from '@/lib/format'
import { kindFill } from '../shared'
import { kindSentence } from './kinds'

export type SizeRow = { key: string; name: string; counts: [EntityKind, number][]; total: number; seq: number }

export function sizeRows(portfolios: StructurePortfolio[]): SizeRow[] {
  return portfolios
    .map((p) => {
      const counts = KINDS.map((k) => [k, p.institutions.filter((i) => i.kind === k).length] as [EntityKind, number]).filter(([, n]) => n > 0)
      return { key: p.portfolio_key, name: shortOf(p), counts, total: p.institutions.length, seq: p.seq }
    })
    .sort((a, b) => b.total - a.total || a.seq - b.seq)
}

function Bar({ row, max, theme }: { row: SizeRow; max: number; theme: Theme }) {
  const { t } = useTranslation('govdetail')
  return (
    <div role="img" aria-label={kindSentence(row.counts) || t('sizes.none')} className="h-2.5 overflow-hidden rounded-full bg-bg3">
      <div className="flex h-full gap-px" style={{ width: `${max ? Math.max(1.5, (row.total / max) * 100) : 0}%` }}>
        {row.counts.map(([k, n]) => (
          <span key={k} style={{ flex: `${n} 1 0%`, ...kindFill(k, theme) }} className="min-w-[2px]" />
        ))}
      </div>
    </div>
  )
}

export function SizeBars({ portfolios, onMinistry }: { portfolios: StructurePortfolio[]; onMinistry(key: string): void }) {
  const { t } = useTranslation('govdetail')
  const [theme] = useTheme()
  const rows = sizeRows(portfolios)
  const max = rows[0]?.total ?? 0
  return (
    <Table role="table" aria-label={t('sizes.tableLabel')} className="block w-full text-left">
      <TableHeader role="rowgroup" className="sr-only">
        <TableRow role="row">
          <TableHead role="columnheader">{t('sizes.colMinistry')}</TableHead>
          <TableHead role="columnheader">{t('sizes.colInstitutions')}</TableHead>
          <TableHead role="columnheader">{t('sizes.colByKind')}</TableHead>
        </TableRow>
      </TableHeader>
      <TableBody role="rowgroup" className="block">
        {rows.map((r) => (
          <TableRow key={r.key} role="row" className="group relative grid min-h-11 grid-cols-[minmax(0,1fr)_auto] items-center gap-x-3 gap-y-1.5 rounded-lg px-2 py-2 hover:bg-bg3 sm:px-3">
            <TableCell role="cell" className="min-w-0">
              <Button variant="inline" type="button" onClick={() => onMinistry(r.key)} className="rounded text-left text-sm font-medium text-ink after:absolute after:inset-0 after:rounded-lg">
                {r.name}
              </Button>
            </TableCell>
            <TableCell role="cell" className="t-num text-sm font-semibold text-ink">
              {fmtInt(r.total)} <span className="sr-only">{t('word.institutions', { count: r.total })}</span>
            </TableCell>
            <TableCell role="cell" className="col-span-2 block">
              <Bar row={r} max={max} theme={theme} />
            </TableCell>
          </TableRow>
        ))}
      </TableBody>
    </Table>
  )
}
