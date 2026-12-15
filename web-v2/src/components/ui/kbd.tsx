import type { ComponentProps } from 'react'
import { cn } from '@/lib/utils'

export function Kbd({ className, ...props }: ComponentProps<'kbd'>) {
  return (
    <kbd
      data-slot="kbd"
      className={cn('inline-grid h-5 min-w-5 place-items-center rounded-[5px] border border-line2 bg-bg3 px-1 font-mono text-[10.5px] text-ink2', className)}
      {...props}
    />
  )
}
