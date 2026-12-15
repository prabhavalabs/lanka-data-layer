import { ScrollArea } from './scroll-area'
import { Dialog as DialogPrimitive } from 'radix-ui'
import { X } from 'lucide-react'
import type * as React from 'react'
import { useTranslation } from 'react-i18next'
import { cn } from '@/lib/utils'

const Dialog = DialogPrimitive.Root
const DialogTrigger = DialogPrimitive.Trigger
const DialogClose = DialogPrimitive.Close
const DialogTitle = DialogPrimitive.Title
const DialogDescription = DialogPrimitive.Description

function DialogOverlay({ className, ...props }: React.ComponentProps<typeof DialogPrimitive.Overlay>) {
  return (
    <DialogPrimitive.Overlay
      className={cn(
        'fixed inset-0 z-[60] bg-[var(--scrim)] backdrop-blur-[3px] data-[state=open]:animate-[overlay-in_200ms_ease-out] data-[state=closed]:animate-[overlay-out_150ms_ease-out_forwards]',
        className,
      )}
      {...props}
    />
  )
}

function DialogContent({ className, children, showClose = true, ...props }: React.ComponentProps<typeof DialogPrimitive.Content> & { showClose?: boolean }) {
  return (
    <DialogPrimitive.Portal>
      <DialogOverlay />
      <DialogPrimitive.Content
        className={cn(
          'fixed top-[14vh] left-1/2 z-[61] w-[calc(100vw-24px)] max-w-lg -translate-x-1/2 rounded-2xl border border-line2 bg-bg2 shadow-lift outline-none data-[state=open]:animate-[pop-in_180ms_var(--ease-out)] data-[state=closed]:animate-[pop-out_120ms_ease-out_forwards]',
          className,
        )}
        {...props}
      >
        {children}
        {showClose && (
          <DialogPrimitive.Close className="pressable absolute top-3 right-3 grid size-8 place-items-center rounded-md text-ink3 hover:bg-bg3 hover:text-ink" aria-label="Close">
            <X className="size-4" />
          </DialogPrimitive.Close>
        )}
      </DialogPrimitive.Content>
    </DialogPrimitive.Portal>
  )
}

/* ---------------------------------------------------------------------------------------------------------------
   The modal: the one surface for content and detail views (there are no side panels or bottom sheets in the app).
   Centred and no taller than its content on a computer (up to 85% of the window, the body scrolls inside); the whole
   screen on a phone, with the close button at the top and the safe areas padded. Radix Dialog gives the focus trap,
   Esc, click-outside, scroll lock and the return of focus to whatever opened it.
   The panel sits inside its own scrim, so a modal opened from another modal stacks above it and dims it, and Esc or
   a click outside closes only the top one.
   --------------------------------------------------------------------------------------------------------------- */

export type ModalSize = 'sm' | 'md' | 'lg' | 'xl' | 'full'

const MODAL_WIDTH: Record<Exclude<ModalSize, 'full'>, string> = {
  sm: 'sm:max-w-[440px]',
  md: 'sm:max-w-[560px]',
  lg: 'sm:max-w-[720px]',
  xl: 'sm:max-w-[960px]',
}

type ModalContentProps = React.ComponentProps<typeof DialogPrimitive.Content> & {
  /** the widest the panel gets from 640px up: sm 440, md 560, lg 720, xl 960; `full` fills the screen at every width */
  size?: ModalSize
  /** `top` pins the panel's top edge, so a panel whose height changes (tabs, a filtered list) does not jump about */
  align?: 'center' | 'top'
  showClose?: boolean
}

function ModalContent({ className, children, size = 'md', align = 'center', showClose = true, ...props }: ModalContentProps) {
  const { t } = useTranslation()
  const full = size === 'full'
  return (
    <DialogPrimitive.Portal>
      <DialogPrimitive.Overlay
        className={cn(
          'fixed inset-0 z-[60] flex justify-center bg-[var(--scrim)] backdrop-blur-[3px] data-[state=open]:animate-[overlay-in_180ms_ease-out] data-[state=closed]:animate-[overlay-out_150ms_ease-out_forwards]',
          !full && 'sm:p-6',
          !full && (align === 'top' ? 'sm:items-start sm:pt-[7.5dvh]' : 'sm:items-center'),
        )}
      >
        <DialogPrimitive.Content
          className={cn(
            'relative flex h-full w-full min-w-0 flex-col overflow-hidden bg-bg2 pt-[env(safe-area-inset-top,0px)] pb-[env(safe-area-inset-bottom,0px)] outline-none data-[state=open]:animate-[modal-in_180ms_var(--ease-out)] data-[state=closed]:animate-[modal-out_140ms_ease-out_forwards]',
            !full && 'sm:h-auto sm:max-h-[85dvh] sm:rounded-2xl sm:border sm:border-line2 sm:p-0 sm:shadow-lift',
            !full && MODAL_WIDTH[size],
            className,
          )}
          {...props}
        >
          {children}
          {showClose && (
            <DialogPrimitive.Close
              className={cn(
                'pressable absolute top-[calc(env(safe-area-inset-top,0px)+8px)] right-2 z-20 grid size-11 place-items-center rounded-lg text-ink3 hover:bg-bg3 hover:text-ink',
                !full && 'sm:top-3 sm:right-3 sm:size-8 sm:rounded-md',
              )}
              aria-label={t('close')}
            >
              <X className="size-[18px] sm:size-4" />
            </DialogPrimitive.Close>
          )}
        </DialogPrimitive.Content>
      </DialogPrimitive.Overlay>
    </DialogPrimitive.Portal>
  )
}

/** The part that stays at the top: leaves room on the right for the close button. */
function ModalHeader({ className, ...props }: React.ComponentProps<'div'>) {
  return <div className={cn('shrink-0 px-5 pt-5 pr-14 pb-3 sm:px-6 sm:pr-14', className)} {...props} />
}

/** The part that scrolls. */
function ModalBody({ className, ref, ...props }: React.ComponentProps<'div'>) {
  return (
    <ScrollArea className="flex-1" viewportRef={ref}>
      <div className={cn('px-5 pb-6 sm:px-6', className)} {...props} />
    </ScrollArea>
  )
}

/** The part that stays at the bottom: actions and links. */
function ModalFooter({ className, ...props }: React.ComponentProps<'div'>) {
  return <div className={cn('flex shrink-0 flex-wrap items-center justify-end gap-2 border-t border-line px-5 py-3 sm:px-6', className)} {...props} />
}

export type DetailModalProps = {
  open: boolean
  onOpenChange(open: boolean): void
  size?: ModalSize
  align?: 'center' | 'top'
  /** the small label above the title */
  eyebrow?: React.ReactNode
  title: React.ReactNode
  /** between the title and the meta line, e.g. who holds an office */
  headerExtra?: React.ReactNode
  /** the visible line under the title; it is also the dialog's description */
  meta?: React.ReactNode
  /** a description for assistive tech only, when there is no `meta` */
  description?: string
  /** stays at the bottom: actions and links */
  footer?: React.ReactNode
  /** false: the children lay out and scroll themselves (tabs with their own scrolling panels) */
  scroll?: boolean
  titleRef?: React.Ref<HTMLHeadingElement>
  headerClassName?: string
  titleClassName?: string
  metaClassName?: string
  bodyClassName?: string
  footerClassName?: string
  /** anything else for the panel: `onOpenAutoFocus`, `onCloseAutoFocus`, `className` */
  contentProps?: Omit<ModalContentProps, 'size' | 'align' | 'children'>
  children?: React.ReactNode
}

/** A detail view in a modal: header (label, title, meta, close) that stays, a body that scrolls, an optional footer that stays. */
function DetailModal({
  open,
  onOpenChange,
  size,
  align,
  eyebrow,
  title,
  headerExtra,
  meta,
  description,
  footer,
  scroll = true,
  titleRef,
  headerClassName,
  titleClassName,
  metaClassName,
  bodyClassName,
  footerClassName,
  contentProps,
  children,
}: DetailModalProps) {
  const described = meta != null || !!description
  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <ModalContent size={size} align={align} {...(described ? {} : { 'aria-describedby': undefined })} {...contentProps}>
        <ModalHeader className={headerClassName}>
          {eyebrow != null && <div className="t-label mb-1.5">{eyebrow}</div>}
          <DialogTitle ref={titleRef} tabIndex={titleRef ? -1 : undefined} className={cn('t-h3 text-ink outline-none', titleClassName)}>
            {title}
          </DialogTitle>
          {headerExtra}
          {meta != null ? (
            <DialogDescription asChild>
              <div className={cn('mt-1.5 flex flex-wrap items-center gap-x-2 gap-y-1 text-[13px] text-ink2', metaClassName)}>{meta}</div>
            </DialogDescription>
          ) : (
            description && <DialogDescription className="sr-only">{description}</DialogDescription>
          )}
        </ModalHeader>
        {scroll ? <ModalBody className={bodyClassName}>{children}</ModalBody> : children}
        {footer != null && <ModalFooter className={footerClassName}>{footer}</ModalFooter>}
      </ModalContent>
    </Dialog>
  )
}

export { Dialog, DialogTrigger, DialogClose, DialogContent, DialogTitle, DialogDescription, DialogOverlay, ModalContent, ModalHeader, ModalBody, ModalFooter, DetailModal }
