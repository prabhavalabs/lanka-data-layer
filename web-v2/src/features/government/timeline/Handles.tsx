import { Button } from '@/components/ui/button'
// The reading line (one date) and the A and B handles (compare). Drag moves them, release commits; the keys step them.
import { useEffect, useLayoutEffect, useRef, useState, type KeyboardEvent, type PointerEvent as ReactPointerEvent, type RefObject } from 'react'
import { cn } from '@/lib/utils'
import { fmtDay } from '../shared'
import { dayIndex, longDay, type Geo, type Scale } from './scale'

const EDGE = 32
const GRIP = 20

export type HandleProps = {
  iso: string
  scale: Scale
  geo: Geo
  /** 'A' or 'B' in compare mode; none for the single reading line */
  letter?: 'A' | 'B'
  ariaLabel: string
  /** which side of the line the date pill sits on */
  side: 'left' | 'right'
  viewport: RefObject<HTMLDivElement | null>
  content: RefObject<HTMLDivElement | null>
  /** show another date while dragging (compare snaps to the gazettes) */
  snapLive?(iso: string): string
  /** the drag was released, or a key moved it */
  onCommit(iso: string): void
  /** the date a key press leads to, or null if the key is not one of ours */
  nextFor(e: Pick<KeyboardEvent, 'key' | 'shiftKey'>, iso: string): string | null
  /** the reader used the timeline (dismisses the first-visit hint) */
  onTouch(): void
}

export function Handle({ iso, scale, geo, letter, ariaLabel, side, viewport, content, snapLive, onCommit, nextFor, onTouch }: HandleProps) {
  const [drag, setDrag] = useState<string | null>(null)
  const live = useRef<{ x: number; raf: number } | null>(null)
  const shown = drag ?? iso
  const x = scale.x(shown)

  // glide to a new date after a click, key or step; follow the pointer 1:1 while dragging; stay put while the zoom redraws the strip
  const last = useRef({ ppd: scale.ppd, width: scale.width })
  const settled = last.current.ppd === scale.ppd && last.current.width === scale.width
  useLayoutEffect(() => {
    last.current = { ppd: scale.ppd, width: scale.width }
  })

  const dateAt = (clientX: number) => {
    const r = content.current?.getBoundingClientRect()
    const raw = scale.iso(clientX - (r?.left ?? 0))
    return snapLive ? snapLive(raw) : raw
  }
  const stop = () => {
    if (live.current) cancelAnimationFrame(live.current.raf)
    live.current = null
  }
  useEffect(() => stop, [])

  const loop = () => {
    const l = live.current
    const vp = viewport.current
    if (!l || !vp) return
    const r = vp.getBoundingClientRect()
    const fromLeft = l.x - r.left
    const fromRight = r.right - l.x
    // near an edge the strip scrolls under the pointer
    if (fromLeft < EDGE) vp.scrollLeft -= 4 + (EDGE - Math.max(fromLeft, 0)) / 3
    else if (fromRight < EDGE) vp.scrollLeft += 4 + (EDGE - Math.max(fromRight, 0)) / 3
    setDrag(dateAt(l.x))
    l.raf = requestAnimationFrame(loop)
  }

  const down = (e: ReactPointerEvent<HTMLButtonElement>) => {
    if (e.button !== 0) return
    e.preventDefault()
    e.currentTarget.setPointerCapture(e.pointerId)
    e.currentTarget.focus()
    onTouch()
    live.current = { x: e.clientX, raf: 0 }
    setDrag(dateAt(e.clientX))
    live.current.raf = requestAnimationFrame(loop)
  }
  const move = (e: ReactPointerEvent) => {
    if (!live.current) return
    live.current.x = e.clientX
    setDrag(dateAt(e.clientX))
  }
  const up = (e: ReactPointerEvent) => {
    if (!live.current) return
    const next = dateAt(e.clientX)
    stop()
    setDrag(null)
    onCommit(next)
  }
  const cancel = () => {
    stop()
    setDrag(null)
  }
  const key = (e: KeyboardEvent) => {
    const next = nextFor(e, iso)
    if (next === null) return
    e.preventDefault()
    onTouch()
    if (next !== iso) onCommit(next)
  }

  const label = letter ? `${letter} ${fmtDay(shown)}` : fmtDay(shown)
  return (
    <div
      data-handle
      data-no-pan
      className={cn('pointer-events-none absolute top-0 left-0 will-change-transform', !drag && settled && 'transition-transform duration-[240ms] ease-[var(--ease-out)] motion-reduce:transition-none')}
      style={{ height: geo.axis + GRIP, transform: `translateX(${x}px)` }}
    >
      <span aria-hidden className="absolute -left-px w-0.5 bg-brand" style={{ top: geo.faces, height: geo.axis - geo.faces }} />
      <span
        aria-hidden
        className={cn('t-num absolute z-[3] rounded-md bg-brand px-1.5 py-px text-[11px] leading-4 font-semibold whitespace-nowrap text-on-brand', side === 'left' ? 'right-1.5' : 'left-1.5')}
        style={{ top: geo.faces + 16 }}
      >
        {label}
      </span>
      <Button variant="inline"
        type="button"
        role="slider"
        aria-label={ariaLabel}
        aria-orientation="horizontal"
        aria-valuemin={0}
        aria-valuemax={scale.days}
        aria-valuenow={dayIndex(shown)}
        aria-valuetext={longDay(shown)}
        data-handle-grip
        onPointerDown={down}
        onPointerMove={move}
        onPointerUp={up}
        onPointerCancel={cancel}
        onKeyDown={key}
        className="group pointer-events-auto absolute flex size-11 -translate-x-1/2 -translate-y-1/2 cursor-ew-resize touch-none items-center justify-center outline-none"
        style={{ left: 0, top: geo.axis }}
      >
        <span className="flex size-5 items-center justify-center rounded-full bg-brand text-[10px] font-bold text-on-brand ring-2 ring-bg2 group-focus-visible:outline-2 group-focus-visible:outline-offset-2 group-focus-visible:outline-brand">
          {letter ?? <span aria-hidden className="h-2 w-1 border-x-[1.2px] border-on-brand" />}
        </span>
      </Button>
    </div>
  )
}
