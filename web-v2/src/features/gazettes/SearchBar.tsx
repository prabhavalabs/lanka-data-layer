import { SearchField } from '@/components/common/SearchField'
import { useEffect, useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { Button } from '@/components/ui/button'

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
      <SearchField
        className="flex-1"
        inputRef={input}
        value={draft}
        onValueChange={setDraft}
        onClear={onClear}
        label={t('search.label')}
        placeholder={t('search.placeholder')}
        clearLabel={t('search.clear')}
        maxLength={400}
        shortcut="/"
      />
      <Button type="submit" className="h-10 max-sm:min-h-10">
        {tc('search')}
      </Button>
    </form>
  )
}
