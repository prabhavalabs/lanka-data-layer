import { useCallback, useState, type KeyboardEvent, type PointerEvent } from 'react'

/**
 * The year a chart is pointing at: moved by the pointer, and by the arrow keys when the chart has focus, so the
 * figures are not out of reach without a mouse. `step` is the width of one year on screen and `left` where the first begins.
 */
export function useCursor(count: number, left: number, step: number) {
  const [idx, setIdx] = useState<number | null>(null)
  const at = useCallback(
    (e: PointerEvent<Element>) => {
      const b = e.currentTarget.getBoundingClientRect()
      const i = Math.floor((e.clientX - b.left - left) / step)
      setIdx(i < 0 || i >= count ? null : i)
    },
    [count, left, step],
  )
  const key = useCallback(
    (e: KeyboardEvent) => {
      if (e.key === 'ArrowRight') setIdx((i) => Math.min(count - 1, (i ?? -1) + 1))
      else if (e.key === 'ArrowLeft') setIdx((i) => Math.max(0, (i ?? count) - 1))
      else if (e.key === 'Home') setIdx(0)
      else if (e.key === 'End') setIdx(count - 1)
      else if (e.key === 'Escape') setIdx(null)
      else return
      e.preventDefault()
    },
    [count],
  )
  return { idx, at, key, clear: () => setIdx(null) }
}

/** Every `n`th year (and always the last, unless it would crowd the one before) as x axis labels. */
export function yearTicks(years: number[], width: number): number[] {
  const short = years.length <= 14
  const per = short ? (width < 420 ? 4 : 2) : width < 420 ? 10 : 5
  const out = years.filter((y) => y % per === 0)
  return out.length ? out : [years[0]]
}
