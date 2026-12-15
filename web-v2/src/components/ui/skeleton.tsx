import type { HTMLAttributes } from 'react'
import { cn } from '@/lib/utils'

type Props = HTMLAttributes<HTMLElement> & { as?: 'div' | 'span' | 'li' }

export function Skeleton({ as: Element = 'div', className, ...props }: Props) {
  return <Element data-slot="skeleton" className={cn('skeleton', className)} {...props} />
}
