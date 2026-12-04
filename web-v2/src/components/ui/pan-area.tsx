import * as React from 'react'
import { ScrollArea } from '@/components/ui/scroll-area'
import { usePan } from '@/lib/usePan'
import { cn } from '@/lib/utils'

type PanAreaProps = {
  children: React.ReactNode
  className?: string
  /** classes for the scrolling element (padding, snap, height) */
  viewportClassName?: string
  /** names the region for assistive tech (required: the region is a tab stop) */
  label: string
  /** the scrolling element, for `scrollLeft` / `scrollTo` from the parent */
  viewportRef?: React.Ref<HTMLDivElement>
  onScroll?: React.UIEventHandler<HTMLDivElement>
  /** soft edges where there is more to see (default true) */
  fades?: boolean
  /** edge fade length in px (default 24) */
  fadeSize?: number
  /** mouse and pen drag to pan (default true); touch always scrolls natively */
  drag?: boolean
  /** keep gliding after a fast release (default true; never under reduced motion) */
  inertia?: boolean
  /** arrow-key step in px; Shift moves 5x (default 80) */
  step?: number
}

/**
 * A horizontally scrolling region with no scrollbar: native scroller (touch, trackpad and Shift+wheel work as usual),
 * mouse drag pans, edge fades and the grab cursor say there is more, and the region is a tab stop that the arrow keys,
 * Home and End move. The vertical wheel scrolls the page. Only this component scrolls sideways.
 */
export function PanArea({ children, className, viewportClassName, label, viewportRef, onScroll, fades = true, fadeSize = 24, drag = true, inertia = true, step = 80 }: PanAreaProps) {
  const inner = React.useRef<HTMLDivElement | null>(null)
  const setRef = React.useCallback(
    (node: HTMLDivElement | null) => {
      inner.current = node
      if (typeof viewportRef === 'function') viewportRef(node)
      else if (viewportRef) (viewportRef as React.RefObject<HTMLDivElement | null>).current = node
    },
    [viewportRef],
  )

  usePan(inner, { enabled: drag, inertia })

  // edge fades and the grab cursor follow what is hidden; written straight to the element so scrolling never re-renders
  const measure = React.useCallback(() => {
    const el = inner.current
    if (!el) return
    const more = el.scrollWidth > el.clientWidth + 1
    const left = more && el.scrollLeft > 1
    const right = more && el.scrollLeft + el.clientWidth < el.scrollWidth - 1
    el.style.setProperty('--fade-l', fades && left ? `${fadeSize}px` : '0px')
    el.style.setProperty('--fade-r', fades && right ? `${fadeSize}px` : '0px')
    el.dataset.overflow = more ? 'true' : 'false'
  }, [fades, fadeSize])

  React.useLayoutEffect(() => {
    const el = inner.current
    if (!el) return
    measure()
    const ro = new ResizeObserver(measure)
    ro.observe(el)
    if (el.firstElementChild) ro.observe(el.firstElementChild)
    return () => ro.disconnect()
  }, [measure])

  const onKeyDown = (e: React.KeyboardEvent<HTMLDivElement>) => {
    const el = inner.current
    // only when the region itself has focus: a focused mark inside keeps its own keys
    if (!el || e.target !== el || e.altKey || e.ctrlKey || e.metaKey) return
    const by = e.shiftKey ? step * 5 : step
    if (e.key === 'ArrowRight') el.scrollBy({ left: by, behavior: 'auto' })
    else if (e.key === 'ArrowLeft') el.scrollBy({ left: -by, behavior: 'auto' })
    else if (e.key === 'Home') el.scrollTo({ left: 0, behavior: 'auto' })
    else if (e.key === 'End') el.scrollTo({ left: el.scrollWidth, behavior: 'auto' })
    else return
    e.preventDefault()
  }

  return (
    <ScrollArea
      type="scroll"
      bars={false}
      className={className}
      viewportRef={setRef}
      viewportClassName={cn('no-scrollbar edge-fade-x touch-pan-x touch-pan-y overscroll-x-contain data-[overflow=true]:pan-grab', viewportClassName)}
      viewportProps={{
        role: 'region',
        tabIndex: 0,
        'aria-label': label,
        onScroll: (e) => {
          measure()
          onScroll?.(e)
        },
        onKeyDown,
      }}
    >
      {children}
    </ScrollArea>
  )
}
