// "A, B and C" for React nodes, in the language's own list grammar (Intl.ListFormat), so a sentence can join parts that carry bold numbers or links.
import { Fragment, type ReactNode } from 'react'
import { intlLocale } from '@/i18n'

export function joinNodes(parts: ReactNode[]): ReactNode {
  if (parts.length <= 1) return parts[0] ?? null
  const pieces = new Intl.ListFormat(intlLocale(), { style: 'long', type: 'conjunction' }).formatToParts(parts.map((_, i) => String(i)))
  return pieces.map((p, i) => <Fragment key={i}>{p.type === 'element' ? parts[Number(p.value)] : p.value}</Fragment>)
}
