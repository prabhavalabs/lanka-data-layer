// The REST endpoint reference, generated at build time from the OpenAPI document (scripts/build-api-reference.mjs):
// one group per tag, each operation with its method, path, summary and query parameters, linked to its entry in the
// interactive reference the API serves at /v2/docs.
import { Fragment } from 'react'
import { useTranslation } from 'react-i18next'
import { apiUrl } from '@/api/http'
import { ScrollArea } from '@/components/ui/scroll-area'
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table'
import { API_REFERENCE, type ApiOperation } from '@/data/api-reference.generated'
import { cn } from '@/lib/utils'

/** The operation's entry in the interactive reference (`/v2/docs`, anchors `#tag/<tag>/operation/<operationId>`). */
export const docsHref = (op: Pick<ApiOperation, 'tag' | 'id'>) => apiUrl(`/v2/docs#tag/${encodeURIComponent(op.tag)}/operation/${encodeURIComponent(op.id)}`)

const PAGING = new Set(['cursor', 'limit'])

export const Method = ({ m }: { m: string }) => <span className={cn('inline-block w-11 font-mono text-[11px] font-medium', m === 'GET' ? 'text-ok' : 'text-warn')}>{m}</span>

export function ApiReference() {
  const { t } = useTranslation('developers')
  const groups = API_REFERENCE.tags.map((tag) => ({ tag, ops: API_REFERENCE.operations.filter((o) => o.tag === tag.name) })).filter((g) => g.ops.length)
  return (
    <div>
      <p className="mb-3 text-[13px] text-ink3">{t('rest.fromSpec', { version: API_REFERENCE.version, count: API_REFERENCE.operations.length })}</p>
      <ScrollArea axis="horizontal" className="rounded-xl border border-line bg-bg2">
        <Table className="w-full min-w-[720px] border-collapse text-left text-[13.5px]">
          <TableHeader>
            <TableRow className="border-b border-line">
              <TableHead className="w-14 px-4 py-2.5" />
              <TableHead className="px-4 py-2.5 font-mono text-[11px] font-normal text-ink3">{t('rest.endpointHead')}</TableHead>
              <TableHead className="w-[34%] px-4 py-2.5 font-mono text-[11px] font-normal text-ink3">{t('rest.paramsHead')}</TableHead>
            </TableRow>
          </TableHeader>
          <TableBody>
            {groups.map(({ tag, ops }) => (
              <Fragment key={tag.name}>
                <TableRow className="border-b border-line bg-bg3/50">
                  <TableHead colSpan={3} scope="colgroup" className="px-4 py-2 text-left font-normal">
                    <span className="font-mono text-[12px] font-medium text-ink">{tag.name}</span>
                    {tag.description && (
                      <span lang="en" className="ml-3 text-[12.5px] text-ink3">
                        {tag.description}
                      </span>
                    )}
                  </TableHead>
                </TableRow>
                {ops.map((op) => {
                  const params = op.params.filter((p) => p.in === 'query' && !PAGING.has(p.name))
                  return (
                    <TableRow key={`${op.method} ${op.path}`} id={`op-${op.id}`} className="border-b border-line align-top last:border-0">
                      <TableCell className="px-4 py-2.5 align-top whitespace-nowrap">
                        <Method m={op.method} />
                      </TableCell>
                      <TableCell className="px-4 py-2.5 align-top">
                        <a href={docsHref(op)} className="link-draw font-mono text-[12.5px] break-all text-ink">
                          {op.path}
                        </a>
                        {op.summary && (
                          <span lang="en" className="mt-0.5 block text-[12.5px] text-ink3">
                            {op.summary}
                          </span>
                        )}
                      </TableCell>
                      <TableCell className="px-4 py-2.5 align-top text-[12px] text-ink2">
                        <span className="flex flex-wrap gap-x-2 gap-y-1">
                          {params.map((p) => (
                            <code key={p.name} title={p.description} className={cn('font-mono', p.required ? 'text-ink' : 'text-ink2')}>
                              {p.name}
                              {p.required && <span aria-label={t('rest.required')}>*</span>}
                            </code>
                          ))}
                          {op.collection && <span className="rounded bg-bg3 px-1.5 font-mono text-[11px] text-ink3">{t('rest.paged')}</span>}
                        </span>
                      </TableCell>
                    </TableRow>
                  )
                })}
              </Fragment>
            ))}
          </TableBody>
        </Table>
      </ScrollArea>
    </div>
  )
}
