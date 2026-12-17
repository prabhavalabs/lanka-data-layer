import { Kbd } from '@/components/ui/kbd'
import { Search, X } from 'lucide-react'
import { useRef, type KeyboardEventHandler, type RefObject } from 'react'
import { useTranslation } from 'react-i18next'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { cn } from '@/lib/utils'

interface SearchFieldProps {
  value: string
  onValueChange: (value: string) => void
  label: string
  placeholder?: string
  clearLabel?: string
  onClear?: () => void
  shortcut?: string
  autoFocus?: boolean
  onKeyDown?: KeyboardEventHandler<HTMLInputElement>
  id?: string
  inputRef?: RefObject<HTMLInputElement | null>
  maxLength?: number
  className?: string
}

export function SearchField({ value, onValueChange, label, placeholder, clearLabel, onClear, shortcut, autoFocus, onKeyDown, id, inputRef, maxLength, className }: SearchFieldProps) {
  const { t } = useTranslation()
  const local = useRef<HTMLInputElement>(null)
  const ref = inputRef ?? local
  function clear() {
    onValueChange('')
    onClear?.()
    ref.current?.focus()
  }

  return (
    <div className={cn('relative min-w-0', className)}>
      <Search className="pointer-events-none absolute top-1/2 left-3 size-4 -translate-y-1/2 text-ink3" aria-hidden />
      <Input
        ref={ref}
        autoFocus={autoFocus}
        id={id}
        type="search"
        enterKeyHint="search"
        autoComplete="off"
        autoCapitalize="off"
        spellCheck={false}
        maxLength={maxLength}
        value={value}
        aria-label={label}
        placeholder={placeholder ?? label}
        onChange={event => onValueChange(event.target.value)}
        onKeyDown={event => {
          onKeyDown?.(event)
          if (!event.defaultPrevented && event.key === 'Escape' && value && !event.nativeEvent.isComposing) {
            event.preventDefault()
            event.stopPropagation()
            clear()
          }
        }}
        className="h-10 truncate rounded-lg border-line2 bg-bg2 pr-10 pl-9 text-ink shadow-none placeholder:text-ink3 sm:text-sm dark:bg-bg2 [&::-webkit-search-cancel-button]:hidden"
      />
      {value ? (
        <Button type="button" variant="ghost" size="icon-sm" className="absolute top-1/2 right-1 -translate-y-1/2" aria-label={clearLabel ?? t('clear')} onClick={clear}>
          <X aria-hidden />
        </Button>
      ) : shortcut && (
        <span aria-hidden className="pointer-events-none absolute top-1/2 right-3 hidden -translate-y-1/2 sm:block"><Kbd>{shortcut}</Kbd></span>
      )}
    </div>
  )
}
