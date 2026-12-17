import { ChevronLeft, ChevronRight } from 'lucide-react'
import type * as React from 'react'
import { cn } from '@/lib/utils'

export type PaginationLabels = {
  /** the name of the landmark, e.g. "Pages of results" */
  nav: string
  previous: string
  next: string
  /** the accessible name of a page link, e.g. "Page 4" */
  page: (n: number) => string
  /** the accessible name of the current page, e.g. "Page 6, current page" */
  current: (n: number) => string
  /** the compact form's text, e.g. "Page 6 of 11" */
  status: (page: number, pages: number) => string
  /** how a number is written (the app's number format) */
  number?: (n: number) => string
}

export type PaginationProps = Omit<React.ComponentProps<'nav'>, 'children'> & {
  /** the current page, from 1 */
  page: number
  /** how many pages there are */
  pages: number
  /** the address of a page: every control is a real link, so a new tab, a middle click and a copied link all work */
  hrefFor: (page: number) => string
  /** a plain click on a page: navigate in place (the link's default is prevented). Modified clicks are left to the browser. */
  onPageChange: (page: number) => void
  labels: PaginationLabels
  /** pages shown on each side of the current one (default 1) */
  siblings?: number
}

/**
 * The pages to show, in order: the first, the last and `siblings` on each side of the current one, with 'gap' where
 * pages are left out. A gap never hides a single page (that page is shown instead), so `1 … 3` never appears.
 */
export function pageItems(page: number, pages: number, siblings = 2): (number | 'gap')[] {
  if (pages <= 1) return [1]
  const from = Math.max(2, page - siblings)
  const to = Math.min(pages - 1, page + siblings)
  const out: (number | 'gap')[] = [1]
  if (from === 3) out.push(2)
  else if (from > 3) out.push('gap')
  for (let n = from; n <= to; n++) out.push(n)
  if (to === pages - 2) out.push(pages - 1)
  else if (to < pages - 2) out.push('gap')
  out.push(pages)
  return out
}

const plainClick = (e: React.MouseEvent) => e.button === 0 && !e.defaultPrevented && !e.metaKey && !e.ctrlKey && !e.shiftKey && !e.altKey

// 44px targets at every width: a pager is used with a thumb as often as with a mouse
const cell =
  'pressable inline-flex h-11 min-w-11 items-center justify-center gap-1.5 rounded-lg px-3 text-sm font-medium tabular-nums outline-none focus-visible:outline-solid'
const idle =
  'border border-transparent text-ink2 [@media(hover:hover)_and_(pointer:fine)]:hover:border-line2 [@media(hover:hover)_and_(pointer:fine)]:hover:bg-bg3 [@media(hover:hover)_and_(pointer:fine)]:hover:text-ink'
const edge =
  'border border-line2 bg-bg2/60 text-ink [@media(hover:hover)_and_(pointer:fine)]:hover:bg-bg3 [@media(hover:hover)_and_(pointer:fine)]:hover:border-ink3/60'

/**
 * A numbered pager: Previous, 1 … 4 5 [6] 7 8 … 11, Next. On a phone the numbers give way to "Page 6 of 11" between
 * the two buttons. It renders nothing when there is one page.
 */
function Pagination({ page, pages, hrefFor, onPageChange, labels, siblings = 1, className, ...props }: PaginationProps) {
  if (pages <= 1) return null
  const num = labels.number ?? String
  const go = (n: number) => (e: React.MouseEvent<HTMLAnchorElement>) => {
    if (!plainClick(e)) return
    e.preventDefault()
    onPageChange(n)
  }
  const step = (n: number, label: string, rel: 'prev' | 'next') => {
    const body = (
      <>
        {rel === 'prev' && <ChevronLeft aria-hidden className="size-4" />}
        <span className="sr-only @min-[820px]:not-sr-only">{label}</span>
        {rel === 'next' && <ChevronRight aria-hidden className="size-4" />}
      </>
    )
    // at an end there is no page to go to: say so, and stay out of the tab order
    return n < 1 || n > pages ? (
      <span data-slot="pagination-step" aria-disabled="true" className={cn(cell, edge, 'pointer-events-none opacity-45')}>
        {body}
      </span>
    ) : (
      <a data-slot="pagination-step" href={hrefFor(n)} rel={rel} onClick={go(n)} className={cn(cell, edge)}>
        {body}
      </a>
    )
  }
  return (
    <nav data-slot="pagination" aria-label={labels.nav} className={cn('@container mx-auto flex w-full min-w-0 items-center justify-center gap-2', className)} {...props}>
      {step(page - 1, labels.previous, 'prev')}
      <p className="px-1 text-center text-sm text-ink2 tabular-nums @min-[540px]:hidden">{labels.status(page, pages)}</p>
      <ol className="hidden items-center gap-1 @min-[540px]:flex">
        {pageItems(page, pages, siblings).map((it, i) =>
          it === 'gap' ? (
            <li key={`gap-${i}`} aria-hidden="true" className="inline-flex h-11 w-8 items-center justify-center text-ink3 select-none">
              …
            </li>
          ) : (
            <li key={it}>
              {it === page ? (
                <a href={hrefFor(it)} aria-current="page" aria-label={labels.current(it)} onClick={go(it)} className={cn(cell, 'border border-ink bg-ink text-bg')}>
                  {num(it)}
                </a>
              ) : (
                <a href={hrefFor(it)} aria-label={labels.page(it)} onClick={go(it)} className={cn(cell, idle)}>
                  {num(it)}
                </a>
              )}
            </li>
          ),
        )}
      </ol>
      {step(page + 1, labels.next, 'next')}
    </nav>
  )
}

export { Pagination }
