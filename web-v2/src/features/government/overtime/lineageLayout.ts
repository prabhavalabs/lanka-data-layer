// Layout for the ministry family tree: one column per full list, bars sized by institutions, ribbons between neighbouring columns.
// Pure functions, so the component only draws. Written here on purpose; it does not share code with the "What changed" flow.
import type { Lineage, LineageColumn, LineageLink } from '@/api/civic'

export const COL_W = 220
export const NODE_W = 10
/** left padding inside a column, before the bar */
export const PAD_L = 12
export const NODE_GAP = 3
export const MIN_NODE_H = 4
/** the plot's height in px (the tallest column fills it) */
export const PLOT_H = 600

export type LNode = {
  id: string
  col: number
  doc_id: string
  key: string
  title: string
  institutions: number
  x: number
  y: number
  h: number
}
export type LRibbon = {
  id: string
  link: LineageLink
  /** institutions carried (the band's thickness is proportional) */
  n: number
  from: LNode
  to: LNode
  /** top edge at each end, and the thickness */
  y0: number
  y1: number
  t: number
  x0: number
  x1: number
  d: string
}
export type LineageLayout = {
  columns: LineageColumn[]
  nodes: LNode[]
  ribbons: LRibbon[]
  byId: Map<string, LNode>
  width: number
  height: number
  /** px per institution */
  scale: number
}

export const nodeId = (doc: string, key: string) => `${doc}|${key}`

export function layoutLineage(lineage: Lineage, plotH = PLOT_H): LineageLayout {
  const columns = [...lineage.columns].sort((a, b) => a.effective_from.localeCompare(b.effective_from))
  const colOf = new Map(columns.map((c, i) => [c.doc_id, i]))

  // one scale for every column, so a bar's height means the same number of institutions everywhere
  const fits = (k: number) => columns.every((c) => c.portfolios.reduce((h, p) => h + Math.max(MIN_NODE_H, p.institutions * k) + NODE_GAP, 0) <= plotH)
  let lo = 0.05
  let hi = 4
  for (let i = 0; i < 24; i++) {
    const mid = (lo + hi) / 2
    if (fits(mid)) lo = mid
    else hi = mid
  }
  const scale = lo

  const byId = new Map<string, LNode>()
  const byCol: LNode[][] = []
  const inLinks = new Map<string, LineageLink[]>()
  const outLinks = new Map<string, LineageLink[]>()
  for (const l of lineage.links) {
    const a = nodeId(l.from_doc, l.from_key)
    const b = nodeId(l.to_doc, l.to_key)
    outLinks.set(a, [...(outLinks.get(a) ?? []), l])
    inLinks.set(b, [...(inLinks.get(b) ?? []), l])
  }

  columns.forEach((c, ci) => {
    // order by where the ministry's institutions came from (barycentre of the column to the left); the first column keeps the given order
    const order = c.portfolios.map((p, idx) => {
      const incoming = inLinks.get(nodeId(c.doc_id, p.portfolio_key)) ?? []
      let sum = 0
      let wt = 0
      for (const l of incoming) {
        const src = byId.get(nodeId(l.from_doc, l.from_key))
        if (src) (sum += (src.y + src.h / 2) * l.institutions), (wt += l.institutions)
      }
      return { p, idx, bary: wt ? sum / wt : Infinity }
    })
    if (ci > 0) order.sort((a, b) => (a.bary === b.bary ? a.idx - b.idx : a.bary - b.bary))
    let y = 0
    const col: LNode[] = []
    for (const { p } of order) {
      const h = Math.max(MIN_NODE_H, p.institutions * scale)
      const n: LNode = { id: nodeId(c.doc_id, p.portfolio_key), col: ci, doc_id: c.doc_id, key: p.portfolio_key, title: p.short_title, institutions: p.institutions, x: ci * COL_W + PAD_L, y, h }
      col.push(n)
      byId.set(n.id, n)
      y += h + NODE_GAP
    }
    byCol.push(col)
  })

  // stack each node's ribbons by the position of the node at the other end, so they do not cross inside a bar
  const slotOut = new Map<LineageLink, number>()
  const slotIn = new Map<LineageLink, number>()
  /** how much a node's ribbons were thinned to fit inside its bar, per end */
  const thick = new Map<string, number>()
  const place = (links: LineageLink[] | undefined, node: LNode, other: (l: LineageLink) => LNode | undefined, into: Map<LineageLink, number>) => {
    if (!links?.length) return
    const sorted = [...links].filter((l) => other(l)).sort((a, b) => (other(a)?.y ?? 0) - (other(b)?.y ?? 0))
    const total = sorted.reduce((s, l) => s + l.institutions * scale, 0)
    const k = total > node.h ? node.h / total : 1
    let y = node.y
    for (const l of sorted) {
      into.set(l, y)
      y += l.institutions * scale * k
    }
    thick.set(node.id + (into === slotOut ? '>' : '<'), k)
  }
  for (const n of byId.values()) {
    place(outLinks.get(n.id), n, (l) => byId.get(nodeId(l.to_doc, l.to_key)), slotOut)
    place(inLinks.get(n.id), n, (l) => byId.get(nodeId(l.from_doc, l.from_key)), slotIn)
  }

  const ribbons: LRibbon[] = []
  for (const l of lineage.links) {
    const from = byId.get(nodeId(l.from_doc, l.from_key))
    const to = byId.get(nodeId(l.to_doc, l.to_key))
    if (!from || !to || !colOf.has(l.from_doc) || !colOf.has(l.to_doc)) continue
    const y0 = slotOut.get(l) ?? from.y
    const y1 = slotIn.get(l) ?? to.y
    const t = Math.max(1, l.institutions * scale * Math.min(thick.get(from.id + '>') ?? 1, thick.get(to.id + '<') ?? 1))
    const x0 = from.x + NODE_W
    const x1 = to.x
    const mx = (x0 + x1) / 2
    const d = `M${x0},${y0}C${mx},${y0} ${mx},${y1} ${x1},${y1}V${y1 + t}C${mx},${y1 + t} ${mx},${y0 + t} ${x0},${y0 + t}Z`
    ribbons.push({ id: `${from.id}>${to.id}`, link: l, n: l.institutions, from, to, y0, y1, t, x0, x1, d })
  }

  const height = Math.max(0, ...byCol.map((c) => (c.length ? c[c.length - 1].y + c[c.length - 1].h : 0)))
  return { columns, nodes: [...byId.values()], ribbons, byId, width: columns.length * COL_W, height, scale }
}

/** Everything a ministry grew out of and turned into: walk the ribbons back and forward from one bar (bands of fewer than `min` institutions are ignored). */
export function trace(layout: LineageLayout, startId: string, min = 2) {
  const nodes = new Set<string>([startId])
  const ribbons = new Set<string>()
  const walk = (dir: 'fwd' | 'back') => {
    const seen = new Set<string>([startId])
    const queue = [startId]
    while (queue.length) {
      const id = queue.shift() as string
      for (const r of layout.ribbons) {
        if (r.n < min) continue
        const hit = dir === 'fwd' ? r.from.id === id : r.to.id === id
        if (!hit) continue
        ribbons.add(r.id)
        const next = dir === 'fwd' ? r.to.id : r.from.id
        nodes.add(next)
        if (!seen.has(next)) (seen.add(next), queue.push(next))
      }
    }
  }
  walk('fwd')
  walk('back')
  return { nodes, ribbons }
}
