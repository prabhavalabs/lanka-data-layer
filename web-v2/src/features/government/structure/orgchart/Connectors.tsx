// The chart's lines: one aria-hidden SVG drawn from where the nodes really are, so it stays attached on resize and when a ministry opens.
import { useCallback, useEffect, useLayoutEffect, useState, type RefObject } from 'react'

type Path = { d: string; open: boolean }
type Drawn = { w: number; h: number; paths: Path[] }
const R = 6
const BUS = 16

export function Connectors({ box }: { box: RefObject<HTMLDivElement | null> }) {
  const [drawn, setDrawn] = useState<Drawn>({ w: 0, h: 0, paths: [] })

  const measure = useCallback(() => {
    const root = box.current
    if (!root) return
    const rb = root.getBoundingClientRect()
    const rel = (el: Element) => {
      const r = el.getBoundingClientRect()
      return { t: r.top - rb.top, b: r.bottom - rb.top, cx: (r.left + r.right) / 2 - rb.left }
    }
    const paths: Path[] = []
    const add = (d: string, open = false) => paths.push({ d, open })
    const pres = root.querySelector('[data-conn="president"]')
    const cab = root.querySelector('[data-conn="cabinet"]')
    if (!pres || !cab) return
    const trunk = rb.width / 2
    const c = rel(cab)
    add(`M${trunk} ${rel(pres).b}V${c.t}`)
    let from = c.b
    for (const row of Array.from(root.querySelectorAll('[data-conn="row"]'))) {
      const nodes = Array.from(row.querySelectorAll('[data-conn="m"]'))
      if (!nodes.length) continue
      const top = rel(nodes[0]).t
      const bus = top - BUS
      add(`M${trunk} ${from}V${bus}`)
      const xs = nodes.map((n) => ({ n, ...rel(n) })).sort((a, b) => a.cx - b.cx)
      const left = xs.filter((x) => x.cx < trunk)
      const right = xs.filter((x) => x.cx >= trunk).reverse()
      for (const [side, dir] of [[left, -1], [right, 1]] as const) {
        side.forEach((x, i) => {
          const open = x.n.getAttribute('data-open') === 'true'
          if (i === 0) add(`M${trunk} ${bus}H${x.cx - dir * R}Q${x.cx} ${bus} ${x.cx} ${bus + R}V${x.t}`, open)
          else add(`M${x.cx} ${bus}V${x.t}`, open)
        })
      }
      const panel = row.nextElementSibling?.getAttribute('data-conn') === 'panel' ? row.nextElementSibling : null
      if (panel) {
        add(`M${trunk} ${bus}V${rel(row).b}`)
        from = rel(panel).b
        const o = xs.find((x) => x.n.getAttribute('data-open') === 'true')
        if (o) add(`M${o.cx} ${o.b}V${rel(panel).t}`, true)
      } else from = bus
    }
    const next: Drawn = { w: Math.round(rb.width), h: Math.round(rb.height), paths }
    setDrawn((prev) => (prev.w === next.w && prev.h === next.h && prev.paths.length === paths.length && prev.paths.every((p, i) => p.d === paths[i].d && p.open === paths[i].open) ? prev : next))
  }, [box])

  // The parent's ref is attached after this child's layout effects run, so on the first commit `box.current` is still
  // null here. Measure in the layout phase when it is there (no flash on later renders), and set up the observers in a
  // passive effect, which runs once every ref is attached.
  useLayoutEffect(() => {
    measure()
  })
  // whenever the box, a row or the open panel changes size, when a transition ends and when web fonts finish loading:
  // rows can move without the box itself changing size
  useEffect(() => {
    measure()
    const root = box.current
    if (!root) return
    const ro = new ResizeObserver(() => measure())
    ro.observe(root)
    root.querySelectorAll('[data-conn="row"], [data-conn="panel"]').forEach((el) => ro.observe(el))
    const onEnd = () => measure()
    root.addEventListener('transitionend', onEnd)
    let live = true
    document.fonts?.ready.then(() => live && measure())
    return () => {
      live = false
      ro.disconnect()
      root.removeEventListener('transitionend', onEnd)
    }
  })

  return (
    <svg aria-hidden className="pointer-events-none absolute inset-0 overflow-visible" width={drawn.w} height={drawn.h} fill="none" strokeWidth={1.5}>
      {drawn.paths.map((p, i) => (
        <path key={i} d={p.d} className={p.open ? 'stroke-brand' : 'stroke-line2'} />
      ))}
    </svg>
  )
}
