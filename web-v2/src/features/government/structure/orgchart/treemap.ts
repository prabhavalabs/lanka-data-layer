// The treemap's maths: ministries sized by institutions, each cut into kind blocks. Pure, so it can be timed.
import { hierarchy, treemap, treemapSquarify } from 'd3-hierarchy'
import { KINDS, shortOf, type EntityKind, type StructurePortfolio } from '@/api/civic'

export type Block = { kind: EntityKind; n: number; x: number; y: number; w: number; h: number }
export type Tile = {
  key: string
  name: string
  count: number
  kinds: [EntityKind, number][]
  x: number
  y: number
  w: number
  h: number
  /** how much of a heading the tile has room for: name over two lines and the count, name on one line and the count, or nothing */
  label: 'full' | 'compact' | false
  blocks: Block[]
}
export type Layout = { tiles: Tile[]; rects: number; ms: number }

/** the whole treemap draws at most this many rects (ministry tiles plus kind blocks) */
export const MAX_RECTS = 192
const HEAD = 38
const HEAD_COMPACT = 20
const PAD = 4

type Ministry = { key: string; name: string; seq: number; count: number; kinds: [EntityKind, number][] }
type Root = { children?: Ministry[]; count?: number }
type Sub = { children?: { kind: EntityKind; n: number }[]; n?: number }

/** @param sources ministries to draw, with every institution (so the size does not change when a kind filter is on) */
export function computeLayout(sources: StructurePortfolio[], w: number, h: number): Layout {
  const t0 = performance.now()
  const items: Ministry[] = sources
    .map((p) => ({ key: p.portfolio_key, name: shortOf(p), seq: p.seq, count: p.institutions.length, kinds: KINDS.map((k) => [k, p.institutions.filter((i) => i.kind === k).length] as [EntityKind, number]).filter(([, n]) => n > 0) }))
    .filter((m) => m.count > 0)
  if (w < 2 || h < 2 || !items.length) return { tiles: [], rects: 0, ms: performance.now() - t0 }
  const root = hierarchy<Root>({ children: items })
    .sum((d) => d.count ?? 0)
    .sort((a, b) => (b.value ?? 0) - (a.value ?? 0) || ((a.data as unknown as Ministry).seq ?? 0) - ((b.data as unknown as Ministry).seq ?? 0))
  const laid = treemap<Root>().size([w, h]).tile(treemapSquarify).paddingInner(PAD)(root)
  let budget = MAX_RECTS - items.length
  const tiles: Tile[] = (laid.children ?? []).map((n) => {
    const m = n.data as unknown as Ministry
    const tw = n.x1 - n.x0
    const th = n.y1 - n.y0
    const label: Tile['label'] = tw >= 150 && th >= 56 ? 'full' : tw >= 56 && th >= 40 ? 'compact' : false
    const top = label === 'full' ? HEAD : label === 'compact' ? HEAD_COMPACT : PAD
    const iw = tw - PAD * 2
    const ih = th - top - PAD
    const blocks: Block[] = []
    if (iw > 2 && ih > 2 && budget >= m.kinds.length) {
      const sub = hierarchy<Sub>({ children: m.kinds.map(([kind, c]) => ({ kind, n: c })) })
        .sum((d) => d.n ?? 0)
        .sort((a, b) => (b.value ?? 0) - (a.value ?? 0))
      const cut = treemap<Sub>().size([iw, ih]).tile(treemapSquarify).paddingInner(2)(sub)
      for (const c of cut.children ?? []) {
        const d = c.data as unknown as { kind: EntityKind; n: number }
        blocks.push({ kind: d.kind, n: d.n, x: PAD + c.x0, y: top + c.y0, w: c.x1 - c.x0, h: c.y1 - c.y0 })
      }
      budget -= blocks.length
    }
    return { key: m.key, name: m.name, count: m.count, kinds: m.kinds, x: n.x0, y: n.y0, w: tw, h: th, label, blocks }
  })
  return { tiles, rects: tiles.length + tiles.reduce((n, t) => n + t.blocks.length, 0), ms: performance.now() - t0 }
}
