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
  /** the width of one column */
  colW: number
}

export const nodeId = (doc: string, key: string) => `${doc}|${key}`

export function layoutLineage(lineage: Lineage, plotH = PLOT_H, colW = COL_W): LineageLayout {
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
      const n: LNode = { id: nodeId(c.doc_id, p.portfolio_key), col: ci, doc_id: c.doc_id, key: p.portfolio_key, title: p.short_title, institutions: p.institutions, x: ci * colW + PAD_L, y, h }
      col.push(n)
      byId.set(n.id, n)
      y += h + NODE_GAP
    }
    // one scale for every column leaves the shorter ones with a blank band at the bottom: spread their bars out (at most 14px per gap) so every normal column ends level
    const used = y - NODE_GAP
    const extra = col.length > 1 ? Math.max(0, Math.min(14, (plotH - used) / (col.length - 1))) : 0
    col.forEach((n, i) => {
      n.y += i * extra
    })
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
  return { columns, nodes: [...byId.values()], ribbons, byId, width: columns.length * colW, height, scale, colW }
}

export type Trace = {
  /** the main line: one lineage, back and forward from the start node */
  nodes: Set<string>
  ribbons: Set<string>
  /** bands of 2+ institutions that touch the main line (and the node at their far end), shown lighter */
  sideNodes: Set<string>
  sideRibbons: Set<string>
  /** the oldest and newest node on the main line */
  firstId: string
  lastId: string
  firstDoc: string
  lastDoc: string
}

const SAME_LINE: ReadonlySet<string> = new Set(['same', 'renamed', 'successor'])

/**
 * One lineage through a ministry: from the start bar, step back and forward one column at a time along the single biggest band
 * (a `same`, `renamed` or `successor` band first; any other band only when it carries at least half of the bar's institutions).
 * Bands of `min`+ institutions that touch the main line are the side set; the walk does not go further from them.
 */
export function trace(layout: LineageLayout, startId: string, min = 2): Trace {
  const nodes = new Set<string>([startId])
  const ribbons = new Set<string>()
  const step = (dir: 'fwd' | 'back') => {
    let id = startId
    for (;;) {
      const node = layout.byId.get(id)
      if (!node) return id
      const around = layout.ribbons.filter((r) => (dir === 'fwd' ? r.from.id === id : r.to.id === id))
      const biggest = (rs: LRibbon[]) => [...rs].sort((a, b) => b.n - a.n)[0]
      const best = biggest(around.filter((r) => SAME_LINE.has(r.link.relation))) ?? (() => {
        const any = biggest(around)
        return any && any.n * 2 >= node.institutions ? any : undefined
      })()
      if (!best) return id
      ribbons.add(best.id)
      id = dir === 'fwd' ? best.to.id : best.from.id
      nodes.add(id)
    }
  }
  const lastId = step('fwd')
  const firstId = step('back')

  const sideNodes = new Set<string>()
  const sideRibbons = new Set<string>()
  for (const r of layout.ribbons) {
    if (r.n < min || ribbons.has(r.id)) continue
    const a = nodes.has(r.from.id)
    const b = nodes.has(r.to.id)
    if (!a && !b) continue
    sideRibbons.add(r.id)
    if (!a) sideNodes.add(r.from.id)
    if (!b) sideNodes.add(r.to.id)
  }
  return { nodes, ribbons, sideNodes, sideRibbons, firstId, lastId, firstDoc: layout.byId.get(firstId)?.doc_id ?? '', lastDoc: layout.byId.get(lastId)?.doc_id ?? '' }
}
