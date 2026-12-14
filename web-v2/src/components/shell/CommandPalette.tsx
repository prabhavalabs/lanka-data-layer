import { useQuery } from '@tanstack/react-query'
import { BookOpen, Database, FileText, Landmark, LineChart, Map as MapIcon, MapPin, Moon, Scale, Sun, Terminal } from 'lucide-react'
import { useTranslation } from 'react-i18next'
import { createContext, useCallback, useContext, useEffect, useMemo, useState, type ReactNode } from 'react'
import { useNavigate } from 'react-router'
import { searchQuery } from '@/api/queries'
import type { SearchHit } from '@/api/types'
import { PcodePlate } from '@/components/common/bits'
import { Command, CommandEmpty, CommandGroup, CommandInput, CommandItem, CommandList, CommandShortcut } from '@/components/ui/command'
import { Dialog, DialogContent, DialogDescription, DialogTitle } from '@/components/ui/dialog'
import { NUMBER_RE, tidyNumber } from '@/features/gazettes/state'
import { useTheme } from '@/lib/hooks'

const Ctx = createContext<{ open: () => void }>({ open: () => {} })
export const useCommandPalette = () => useContext(Ctx)

const ICON = { area: MapPin, dataset: Database, indicator: LineChart, place: MapPin } as const

export function CommandPaletteProvider({ children }: { children: ReactNode }) {
  const { t } = useTranslation('shell')
  const { t: tc } = useTranslation()
  const [open, setOpen] = useState(false)
  const [q, setQ] = useState('')
  const navigate = useNavigate()
  const [theme, setTheme] = useTheme()
  const { data: hits = [] } = useQuery({ ...searchQuery(q), enabled: open })

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 'k') {
        e.preventDefault()
        setOpen((o) => !o)
      }
    }
    window.addEventListener('keydown', onKey)
    return () => window.removeEventListener('keydown', onKey)
  }, [])

  const go = useCallback(
    (href: string) => {
      setOpen(false)
      setQ('')
      navigate(href)
    },
    [navigate],
  )

  const groups = useMemo(() => {
    const g: Record<string, SearchHit[]> = {}
    for (const h of hits) (g[h.kind] ??= []).push(h)
    return (['area', 'dataset', 'indicator', 'place'] as const).filter((k) => g[k]?.length).map((k) => [k, g[k].slice(0, q ? 8 : 5)] as const)
  }, [hits, q])

  const api = useMemo(() => ({ open: () => setOpen(true) }), [])

  return (
    <Ctx.Provider value={api}>
      {children}
      <Dialog open={open} onOpenChange={setOpen}>
        {/* Opened by keyboard hundreds of times a day: no enter/exit animation. */}
        <DialogContent showClose={false} className="top-[12vh] max-w-[620px] overflow-hidden p-0 !animate-none" aria-describedby={undefined}>
          <DialogTitle className="sr-only">{t('palette.title')}</DialogTitle>
          <DialogDescription className="sr-only">{t('palette.description')}</DialogDescription>
          <Command shouldFilter={false} loop>
            <CommandInput value={q} onValueChange={setQ} placeholder={t('palette.placeholder')} />
            <CommandList>
              <CommandEmpty>{t('palette.empty', { q })}</CommandEmpty>
              {groups.map(([kind, items]) => {
                const Icon = ICON[kind]
                return (
                  <CommandGroup key={kind} heading={t(`palette.groups.${kind}`)}>
                    {items.map((h) => (
                      <CommandItem key={h.kind + h.id} value={h.kind + h.id} onSelect={() => go(h.href)}>
                        <Icon />
                        <span className="min-w-0 flex-1">
                          <span className="block truncate text-ink">{h.title}</span>
                          <span className="block truncate text-xs text-ink3">{h.subtitle}</span>
                        </span>
                        {h.code && (h.kind === 'area' ? <PcodePlate code={h.code} size="sm" /> : <CommandShortcut>{h.code}</CommandShortcut>)}
                      </CommandItem>
                    ))}
                  </CommandGroup>
                )
              })}
              {NUMBER_RE.test(q.trim()) && (
                <CommandGroup>
                  <CommandItem value="open-gazette" onSelect={() => go(`/gazettes?no=${encodeURIComponent(tidyNumber(q))}`)}>
                    <FileText /> {t('palette.openGazette', { number: tidyNumber(q) })}
                  </CommandItem>
                </CommandGroup>
              )}
              {!q && (
                <CommandGroup heading={t('palette.goTo')}>
                  <CommandItem value="go-explore" onSelect={() => go('/explore')}>
                    <MapIcon /> {t('palette.exploreMap')}
                  </CommandItem>
                  <CommandItem value="go-data" onSelect={() => go('/data')}>
                    <Database /> {t('palette.dataCatalogue')}
                  </CommandItem>
                  <CommandItem value={`go-finances ${t('palette.financesKeywords')}`} onSelect={() => go('/finances')}>
                    <Landmark /> {t('palette.publicFinances')}
                  </CommandItem>
                  <CommandItem value="go-gazettes" onSelect={() => go('/gazettes')}>
                    <FileText /> {t('palette.searchGazettes')}
                  </CommandItem>
                  <CommandItem value="go-dev" onSelect={() => go('/developers')}>
                    <Terminal /> {t('palette.developers')}
                  </CommandItem>
                  <CommandItem value={`go-credits ${t('palette.creditsKeywords')}`} onSelect={() => go('/credits')}>
                    <Scale /> {t('palette.credits')}
                  </CommandItem>
                  <CommandItem value="go-area" onSelect={() => go('/area/LK11')}>
                    <BookOpen /> {t('palette.areaColombo')}
                  </CommandItem>
                  <CommandItem
                    value="toggle-theme"
                    onSelect={() => {
                      setTheme(theme === 'dark' ? 'light' : 'dark')
                      setOpen(false)
                    }}
                  >
                    {theme === 'dark' ? <Sun /> : <Moon />} {theme === 'dark' ? tc('theme.toLight') : tc('theme.toDark')}
                  </CommandItem>
                </CommandGroup>
              )}
            </CommandList>
            <div className="flex items-center gap-4 border-t border-line px-4 py-2 font-mono text-[11px] text-ink3">
              <span>{t('palette.hintNavigate')}</span>
              <span>{t('palette.hintOpen')}</span>
              <span>{t('palette.hintClose')}</span>
              <span className="ml-auto">resolve_place · search_catalog</span>
            </div>
          </Command>
        </DialogContent>
      </Dialog>
    </Ctx.Provider>
  )
}
