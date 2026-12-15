import * as React from "react"
import { cn } from "@/lib/utils"
import { ScrollArea as ScrollAreaPrimitive } from "radix-ui"

type ScrollAreaProps = React.ComponentProps<typeof ScrollAreaPrimitive.Root> & {
  /** the scrolling element itself, for `scrollLeft`, `scrollTo` and pointer handling */
  viewportRef?: React.Ref<HTMLDivElement>
  viewportClassName?: string
  /** extra props for the viewport (role, tabIndex, aria-label, key handlers) */
  viewportProps?: Omit<React.ComponentProps<typeof ScrollAreaPrimitive.Viewport>, 'ref' | 'className' | 'children'>
  /** false: still scrolls natively, but draws no scrollbar (used by PanArea) */
  bars?: boolean
  axis?: 'vertical' | 'horizontal' | 'both'
}

function ScrollArea({
  className,
  children,
  viewportRef,
  viewportClassName,
  viewportProps,
  bars = true,
  axis = bars ? 'vertical' : 'horizontal',
  ...props
}: ScrollAreaProps) {
  return (
    <ScrollAreaPrimitive.Root
      data-slot="scroll-area"
      data-axis={axis}
      className={cn("relative grid min-h-0 min-w-0 grid-cols-[minmax(0,1fr)] grid-rows-[minmax(0,1fr)] overflow-hidden", className)}
      {...props}
    >
      <ScrollAreaPrimitive.Viewport
        data-slot="scroll-area-viewport"
        ref={viewportRef}
        className={cn('min-h-0 min-w-0 max-h-[inherit] w-full overscroll-contain rounded-[inherit] transition-[color,box-shadow] outline-none focus-visible:ring-[3px] focus-visible:ring-ring/50 focus-visible:outline-1', viewportClassName)}
        {...viewportProps}
      >
        {children}
      </ScrollAreaPrimitive.Viewport>
      {bars ? (
        <>
          {axis !== 'horizontal' && <ScrollBar />}
          {axis !== 'vertical' && <ScrollBar orientation="horizontal" />}
        </>
      ) : (
        // Radix sets the viewport to `overflow-x: hidden` until a horizontal scrollbar is mounted, so mount one that draws nothing:
        // the scroller stays native (wheel, trackpad, touch, scrollLeft) and nothing is visible.
        <ScrollBar orientation="horizontal" className="pointer-events-none h-0 border-0 p-0 opacity-0" />
      )}
      <ScrollAreaPrimitive.Corner />
    </ScrollAreaPrimitive.Root>
  )
}

function ScrollBar({
  className,
  orientation = "vertical",
  ...props
}: React.ComponentProps<typeof ScrollAreaPrimitive.ScrollAreaScrollbar>) {
  return (
    <ScrollAreaPrimitive.ScrollAreaScrollbar
      data-slot="scroll-area-scrollbar"
      orientation={orientation}
      className={cn(
        "flex touch-none p-px transition-colors select-none",
        orientation === "vertical" &&
          "h-full w-2.5 border-l border-l-transparent",
        orientation === "horizontal" &&
          "h-2.5 flex-col border-t border-t-transparent",
        className
      )}
      {...props}
    >
      <ScrollAreaPrimitive.ScrollAreaThumb
        data-slot="scroll-area-thumb"
        className="relative flex-1 rounded-full bg-ink3/50 hover:bg-ink3"
      />
    </ScrollAreaPrimitive.ScrollAreaScrollbar>
  )
}

export { ScrollArea, ScrollBar }
