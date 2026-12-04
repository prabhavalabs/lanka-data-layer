import { Search, X } from 'lucide-react'
import { useEffect, useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { Button } from '@/components/ui/button'
import { Kbd } from '@/components/common/bits'

/** `value` is what the URL holds (words, or a gazette number); the text is only sent on submit. `/` focuses the box. */
export function SearchBar({ value, onSubmit, onClear }: { value: string; onSubmit: (text: string) => void; onClear: () => void }) {
  const { t } = useTranslation('gazettes')
  const { t: tc } = useTranslation()
  const [draft, setDraft] = useState(value)
  const input = useRef<HTMLInputElement>(null)
  useEffect(() => setDraft(value), [value])
  useEffect(() => {
    const on = (e: KeyboardEvent) => {
      const el = e.target as HTMLElement | null
      if (e.key !== '/' || e.metaKey || e.ctrlKey || e.altKey || el?.closest('input, textarea, select, [contenteditable="true"]')) return
      e.preventDefault()
      input.current?.focus()
      input.current?.select()
    }
    window.addEventListener('keydown', on)
    return () => window.removeEventListener('keydown', on)
  }, [])

  return (
    <form
      role="search"
      onSubmit={(e) => {
        e.preventDefault()
        onSubmit(draft)
      }}
      className="flex gap-2.5"
    >
      <label className="relative min-w-0 flex-1">
        <span className="sr-only">{t('search.label')}</span>
        <Search className="pointer-events-none absolute top-1/2 left-4 size-[18px] -translate-y-1/2 text-ink3" aria-hidden />
        <input
          ref={input}
          type="search"
          value={draft}
          onChange={(e) => setDraft(e.target.value)}
          placeholder={t('search.placeholder')}
          enterKeyHint="search"
          autoCapitalize="off"
          autoComplete="off"
          spellCheck={false}
          maxLength={400}
          className="h-12 w-full rounded-xl border border-line2 bg-bg2 pr-20 pl-11 text-base text-ink outline-none placeholder:text-ink3 focus-visible:border-ink3 [&::-webkit-search-cancel-button]:hidden"
        />
        <span className="absolute top-1/2 right-2 flex -translate-y-1/2 items-center gap-1">
          {draft ? (
            <button
              type="button"
              onClick={() => {
                setDraft('')
                onClear()
                input.current?.focus()
              }}
              className="pressable grid size-9 place-items-center rounded-md text-ink3 hover:bg-bg3 hover:text-ink"
              aria-label={t('search.clear')}
            >
              <X className="size-4" aria-hidden />
            </button>
          ) : (
            <span aria-hidden className="hidden sm:inline-flex">
              <Kbd>/</Kbd>
            </span>
          )}
        </span>
      </label>
      <Button type="submit" size="lg" className="hidden h-12 px-6 sm:inline-flex">
        {tc('search')}
      </Button>
    </form>
  )
}
