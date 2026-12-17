import { Button } from '@/components/ui/button'
import { ArrowUpRight } from 'lucide-react'
import { useTranslation } from 'react-i18next'
import { FILE_LANGS, type FileLang, type Gazette, type GazetteFile } from '@/api/gazettes'
import { fmtInt, fmtNum } from '@/lib/format'
import { cn } from '@/lib/utils'

/** Each language's name in its own script (never translated: a reader looks for their own). */
export const NATIVE: Record<FileLang, string> = { en: 'English', si: 'සිංහල', ta: 'தமிழ்' }

export const MB = 1_000_000
export function useSize() {
  const { t } = useTranslation('gazettes')
  return (f: GazetteFile) => {
    const parts: string[] = []
    if (f.pages) parts.push(t('file.pages', { count: f.pages, n: fmtInt(f.pages) }))
    if (f.bytes) parts.push(f.bytes >= MB ? t('file.mb', { n: fmtNum(f.bytes / MB, f.bytes >= 10 * MB ? 0 : 1) }) : t('file.kb', { n: fmtInt(Math.max(1, Math.round(f.bytes / 1000))) }))
    return parts.join(' · ')
  }
}

/**
 * One link per language. A copy on GitHub opens there in a new tab (a reference copy of the PDF; the site never shows gazettes inside itself).
 * A file that is only on our server so far is shown as plain text, not as a link, because its address does not work yet.
 * A language the archive does not hold is named in one line.
 */
export function FileLinks({ g, stacked = false, className }: { g: Pick<Gazette, 'files' | 'number'>; stacked?: boolean; className?: string }) {
  const { t } = useTranslation('gazettes')
  const size = useSize()
  const have = new Map(g.files.map((f) => [f.lang, f]))
  const missing = FILE_LANGS.filter((l) => !have.has(l))
  return (
    <div className={cn('flex flex-wrap items-center gap-x-2 gap-y-2', stacked && 'flex-col items-stretch', className)}>
      {FILE_LANGS.filter((l) => have.has(l)).map((l) => {
        const f = have.get(l)!
        const detail = size(f)
        const label = (
          <>
            <span lang={l} className="font-medium text-ink">
              {NATIVE[l]}
            </span>
            {detail && <span className="t-num text-ink3">{detail}</span>}
          </>
        )
        const direct = f.url && f.status === 'ok'
        if (direct) {
          const where = f.host === 'github' ? t('file.github') : t('file.publisher')
          return (
            <Button asChild key={l} variant="outline" size="sm" className="h-auto min-h-11 max-w-full flex-wrap gap-y-1 px-2.5 text-[12.5px] font-normal whitespace-normal sm:min-h-8">
              <a
              href={f.url!}
              target="_blank"
              rel="noreferrer noopener"
              aria-label={t('file.aria', { language: NATIVE[l], detail: detail || t('file.noDetail'), where })}
            >
              {label}
              <span className="inline-flex items-center gap-0.5 text-ink3">
                {where}
                <ArrowUpRight className="size-3" aria-hidden />
              </span>
              </a>
            </Button>
          )
        }
        return (
          <span key={l} className="inline-flex min-h-8 flex-wrap items-center gap-x-2 rounded-md border border-dashed border-line2 px-2.5 text-[12.5px] text-ink2" title={t('file.notYetHint')}>
            {label}
            <span className="text-ink3">{t('file.notYet')}</span>
          </span>
        )
      })}
      {missing.length > 0 && (
        <span className="text-[12.5px] text-ink3">
          {t('file.missing', { languages: missing.map((l) => NATIVE[l]).join(' · ') })}
        </span>
      )}
    </div>
  )
}
