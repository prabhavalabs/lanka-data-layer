import { Check, ChevronsUpDown } from 'lucide-react'
import * as React from 'react'
import { Button } from '@/components/ui/button'
import { Command, CommandEmpty, CommandGroup, CommandInput, CommandItem, CommandList } from '@/components/ui/command'
import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover'
import { Sheet, SheetContent, SheetDescription, SheetTitle } from '@/components/ui/sheet'
import { useMediaQuery } from '@/lib/hooks'
import { cn } from '@/lib/utils'

export type ComboItem<T = unknown> = {
  /** unique id; cmdk matches on it, so it should read like the thing ("2412/08 25 Nov 2024") */
  value: string
  /** extra words the search matches (number forms, date forms, names, kinds) */
  keywords?: string[]
  /** shown but not choosable (for example "already chosen" in the other picker) */
  disabled?: boolean
  /** carried back to `onChange` and `renderItem` */
  data: T
}
export type ComboGroup<T> = { key: string; heading?: React.ReactNode; items: ComboItem<T>[] }

/** lower-case, strip punctuation (keeping `/` and `-` as spaces), collapse spaces: "2412/08" and "2412 08" compare equal */
export const normalize = (s: string) =>
  s
    .toLowerCase()
    .normalize('NFKD')
    .replace(/[\u0300-\u036f]/g, '')
    .replace(/[^a-z0-9\u0d80-\u0dff\u0b80-\u0bff]+/g, ' ')
    .trim()

/** every search word must be found in the value or in some keyword (AND), so "sirisena 2015" and "nov 2019" work */
export function tokenFilter(value: string, search: string, keywords: string[] = []): number {
  const tokens = normalize(search).split(' ').filter(Boolean)
  if (!tokens.length) return 1
  const hay = [value, ...keywords].map(normalize)
  const squashed = hay.map((h) => h.replace(/ /g, ''))
  let score = 0
  for (const t of tokens) {
    const hit = hay.findIndex((h, i) => h.includes(t) || squashed[i].includes(t))
    if (hit < 0) return 0
    score += hay[hit].startsWith(t) ? 2 : 1
  }
  return score / tokens.length
}

type ComboboxProps<T> = {
  /** the selected item's `value`, or null (a free value that is not in the list is fine: renderValue shows it) */
  value: string | null
  onChange: (item: ComboItem<T>) => void
  groups: ComboGroup<T>[]
  /** items made from the search text itself ("Use 12 Mar 2021"); always shown first and never filtered out (cmdk forceMount) */
  dynamicItems?: (query: string) => ComboItem<T>[]
  renderItem: (item: ComboItem<T>, state: { selected: boolean }) => React.ReactNode
  /** the trigger's content; receives the selected item (null when `value` is not in the list) */
  renderValue: (selected: ComboItem<T> | null) => React.ReactNode
  /** cmdk filter; the default is `tokenFilter` */
  filter?: (value: string, search: string, keywords?: string[]) => number
  placeholder?: string
  emptyText?: React.ReactNode
  footer?: React.ReactNode
  /** accessible name of the trigger, the sheet title and the search box */
  label: string
  /** the trigger's accessible name when it should include the value ("From, 27 Sep 2024"); defaults to `label` */
  triggerLabel?: string
  /** the sheet's one-line description for assistive tech */
  description?: string
  className?: string
  triggerClassName?: string
  contentClassName?: string
  id?: string
  disabled?: boolean
}

/**
 * Popover + Command on wide screens; the same Command in a bottom sheet (80svh) below 640px, so the keyboard does not
 * cover the list and the search box is 16px (no iOS zoom). Focus returns to the trigger on close.
 */
export function Combobox<T>({
  value,
  onChange,
  groups,
  dynamicItems,
  renderItem,
  renderValue,
  filter = tokenFilter,
  placeholder = 'Search',
  emptyText = 'Nothing matches.',
  footer,
  label,
  triggerLabel,
  description,
  className,
  triggerClassName,
  contentClassName,
  id,
  disabled,
}: ComboboxProps<T>) {
  const [open, setOpen] = React.useState(false)
  const [query, setQuery] = React.useState('')
  const phone = useMediaQuery('(max-width: 639.98px)')
  const trigger = React.useRef<HTMLButtonElement>(null)
  const triggerWidth = React.useRef(0)

  const selected = React.useMemo(() => {
    for (const g of groups) for (const i of g.items) if (i.value === value) return i
    return null
  }, [groups, value])

  const extra = React.useMemo(() => (dynamicItems && query.trim() ? dynamicItems(query) : []), [dynamicItems, query])

  const setOpenAndReset = (next: boolean) => {
    if (next) triggerWidth.current = trigger.current?.offsetWidth ?? 0
    setOpen(next)
    if (!next) setQuery('')
  }
  const pick = (item: ComboItem<T>) => {
    if (item.disabled) return
    onChange(item)
    setOpenAndReset(false)
    trigger.current?.focus()
  }

  const item = (it: ComboItem<T>, forceMount?: boolean) => (
    <CommandItem key={it.value} value={it.value} keywords={it.keywords} disabled={it.disabled} forceMount={forceMount} onSelect={() => pick(it)} className={cn('data-[disabled=true]:opacity-50', phone && 'min-h-11')}>
      <div className="min-w-0 flex-1">{renderItem(it, { selected: it.value === value })}</div>
      <Check className={cn('size-4 text-brand-ink', it.value === value ? 'opacity-100' : 'opacity-0')} aria-hidden />
    </CommandItem>
  )

  const list = (
    <Command label={label} filter={filter} shouldFilter className="min-h-0 flex-col bg-transparent">
      <CommandInput value={query} onValueChange={setQuery} placeholder={placeholder} aria-label={label} className={phone ? 'text-[16px]' : undefined} />
      <CommandList className={phone ? 'max-h-none min-h-0 flex-1' : 'max-h-[min(52vh,420px)] min-h-0 flex-1'}>
        <CommandEmpty>{emptyText}</CommandEmpty>
        {extra.length > 0 && <CommandGroup>{extra.map((it) => item(it, true))}</CommandGroup>}
        {groups.map((g) => (
          <CommandGroup key={g.key} heading={g.heading}>
            {g.items.map((it) => item(it))}
          </CommandGroup>
        ))}
      </CommandList>
      {footer && <div className="border-t border-line px-3.5 py-2.5 text-xs text-ink3">{footer}</div>}
    </Command>
  )

  const button = (
    <Button
      ref={trigger}
      id={id}
      type="button"
      variant="outline"
      role="combobox"
      aria-expanded={open}
      aria-haspopup="listbox"
      aria-label={triggerLabel ?? label}
      disabled={disabled}
      {...(phone ? { onClick: () => setOpenAndReset(!open) } : {})}
      className={cn('h-10 w-full justify-between gap-2 rounded-lg px-3 text-left font-normal', triggerClassName)}
    >
      <span className="flex min-w-0 flex-1 items-center gap-2 truncate">{renderValue(selected)}</span>
      <ChevronsUpDown className="size-4 text-ink3" aria-hidden />
    </Button>
  )

  if (phone) {
    return (
      <div className={className}>
        {button}
        <Sheet open={open} onOpenChange={setOpenAndReset}>
          <SheetContent
            side="bottom"
            className="h-[80svh]"
            onCloseAutoFocus={(e) => {
              e.preventDefault()
              trigger.current?.focus()
            }}
          >
            <div className="px-4 pt-4 pr-14 pb-2">
              <SheetTitle className="t-h3">{label}</SheetTitle>
              <SheetDescription className="sr-only">{description ?? `Type to filter, then choose an option for ${label}.`}</SheetDescription>
            </div>
            <div className="flex min-h-0 flex-1 flex-col">{list}</div>
          </SheetContent>
        </Sheet>
      </div>
    )
  }

  return (
    <div className={className}>
      <Popover open={open} onOpenChange={setOpenAndReset}>
        {/* the Popover owns the trigger's aria wiring; the Button above supplies role and label */}
        <PopoverTrigger asChild>{button}</PopoverTrigger>
        <PopoverContent
          align="start"
          side="bottom"
          collisionPadding={{ top: 76, bottom: 12, left: 12, right: 12 }}
          style={{ width: Math.max(triggerWidth.current, 360), maxWidth: 'calc(100vw - 24px)', maxHeight: 'var(--radix-popover-content-available-height)' }}
          className={cn('flex flex-col overflow-hidden p-0', contentClassName)}
          onCloseAutoFocus={(e) => {
            e.preventDefault()
            trigger.current?.focus()
          }}
        >
          {list}
        </PopoverContent>
      </Popover>
    </div>
  )
}
