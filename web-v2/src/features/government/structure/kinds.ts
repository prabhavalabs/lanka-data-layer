// Kind names and sentences for the Structure and Compare views. They read the active language when called, so a component that uses `useTranslation` re-renders them on a switch.
import type { EntityKind } from '@/api/civic'
import { i18n } from '@/i18n'
import { fmtInt } from '@/lib/format'

export const kindName = (k: EntityKind) => i18n.t(`govdetail:kind.${k}`)

/** "3 departments, 2 corporations" */
export const kindSentence = (counts: readonly (readonly [EntityKind, number])[]) =>
  counts.map(([k, n]) => i18n.t('govdetail:kindCount', { n: fmtInt(n), kind: kindName(k).toLocaleLowerCase() })).join(', ')
