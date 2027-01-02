import { FileText, Database, LineChart, MapPin, Moon, Sun, UserRound, Languages } from 'lucide-react'
import { useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { useNavigate } from 'react-router'
import { useSearch } from '@/api/real/search'
import { Command, CommandGroup, CommandInput, CommandItem, CommandList, CommandShortcut } from '@/components/ui/command'
import { Dialog, DialogContent, DialogTitle } from '@/components/ui/dialog'
import { tokenFilter } from '@/components/ui/combobox'
import { NUMBER_RE, tidyNumber } from '@/features/gazettes/state'
import { LANGS, setLanguage, useLang } from '@/i18n'
import { useTheme } from '@/lib/hooks'
import { destinations } from './navigation'

const icons = { area: MapPin, place: MapPin, dataset: Database, indicator: LineChart, person: UserRound, document: FileText }

export default function SearchDialog({ close }: { close: () => void }) {
  const { t } = useTranslation('shell')
  const { t: tc } = useTranslation()
  const [text, setText] = useState('')
  const manual = useRef(false)
  const [selected, setSelected] = useState('')
  const q = text.trim()
  const { hits, busy } = useSearch(q)
  const navigate = useNavigate()
  const lang = useLang()
  const [theme, setTheme] = useTheme()
  function go(href: string) {
    close()
    navigate(href)
  }
  const shortcuts: Record<string, string> = {
    '/data': t('palette.dataCatalogue'), '/finances': t('palette.financesKeywords'), '/economy': t('palette.economyKeywords'), '/homes': t('palette.homesKeywords'), '/vehicle-tax': t('palette.vehicleTaxKeywords'), '/ask': t('palette.askKeywords'), '/developers': t('palette.developers'),
    '/credits': t('palette.creditsKeywords') + ' ' + t('palette.credits'), '/explore': t('palette.exploreMap'), '/area/LK11': t('nav.areas') + ' ' + t('palette.areaColombo'),
  }
  const pages = [...destinations, ...([
    ['/developers#rest', 'footer.restApi'], ['/developers#mcp', 'footer.mcpServer'], ['/developers#cli', 'footer.cli'],
    ['/developers#bulk', 'footer.bulkDownloads'], ['/privacy', 'footer.privacy'], ['/terms#licensing', 'footer.licensing'],
    ['/terms#takedown', 'footer.takedown'],
  ] as const).map(([to, label]) => ({ to, label, icon: FileText }))].filter(({ to, label }) =>
    q ? tokenFilter(t(label), q, [to.split('/LK')[0], shortcuts[to] ?? '']) : !to.includes('#'))
  const toggle = theme === 'dark' ? tc('theme.toLight') : tc('theme.toDark')
  const showTheme = tokenFilter(toggle, q, ['theme', 'light', 'dark']) > 0
  const languages = LANGS.filter(l => l.code !== lang && tokenFilter(l.native, q, [l.english, tc('language.label')]))
  const number = NUMBER_RE.test(q)
  const exact = (id: string) => id.toLowerCase() === q.toLowerCase()
  const groups = (['area', 'place', 'dataset', 'indicator', 'person', 'document'] as const)
    .map(kind => ({ kind, items: hits.filter(h => h.kind === kind).slice(0, 5) })).filter(g => g.items.length)
    .sort((a, b) => Number(b.items.some(h => exact(h.id))) - Number(a.items.some(h => exact(h.id))))
  // Results arrive independently. Follow the top match until the reader chooses another item.
  const archive = !busy && q && !number && q.split(/\s+/).length <= 12
  const firstHit = groups[0]?.items[0]
  const preferred = number ? 'number' : firstHit && exact(firstHit.id) ? firstHit.href
    : pages[0]?.to ?? firstHit?.href ?? (showTheme ? 'theme' : languages[0]?.code) ?? (archive ? 'archive' : '')
  return (
    <Dialog open onOpenChange={v => { if (!v) close() }}>
      <DialogContent showClose={false} className="top-[10dvh] max-w-[620px] overflow-hidden p-0" aria-describedby={undefined}>
        <DialogTitle className="sr-only">{t('palette.title')}</DialogTitle>
        <Command
          shouldFilter={false}
          loop
          label={t('palette.title')}
          value={selected || preferred}
          onKeyDownCapture={e => {
            if (['ArrowDown', 'ArrowUp', 'Home', 'End'].includes(e.key)) manual.current = true
          }}
          onPointerMoveCapture={() => { manual.current = true }}
          onValueChange={value => { if (manual.current) setSelected(value) }}
        >
          <CommandInput value={text} onValueChange={value => {
            manual.current = false
            setSelected('')
            setText(value)
          }} maxLength={200} placeholder={t('palette.placeholder')} aria-label={t('palette.description')} />
          <CommandList className="h-[min(56dvh,420px)] max-h-none" aria-busy={busy}>
            {number && (
              <CommandItem value="number" onSelect={() => go('/gazettes?type=all&no=' + encodeURIComponent(tidyNumber(q)))}>
                <FileText /> {t('palette.openGazette', { number: tidyNumber(q) })}
              </CommandItem>
            )}
            {!!pages.length && <CommandGroup heading={t('palette.goTo')}>
              {pages.map(({ to, label, icon: Icon }) => (
                <CommandItem key={to} value={to} onSelect={() => go(to)}><Icon />{t(label)}</CommandItem>
              ))}
            </CommandGroup>}
            {groups.map(({ kind, items }) => {
              const Icon = icons[kind]
              return (
                <CommandGroup key={kind} heading={t(`palette.groups.${kind}`)}>
                  {items.map(h => (
                    <CommandItem key={h.href} value={h.href} onSelect={() => go(h.href)}>
                      <Icon />
                      <span className="min-w-0 flex-1">
                        <span className="block truncate text-ink" title={h.title}>{h.title}</span>
                        <span className="block truncate text-xs text-ink3">{h.subtitle}</span>
                      </span>
                      {h.code && <CommandShortcut>{h.code}</CommandShortcut>}
                    </CommandItem>
                  ))}
                </CommandGroup>
              )
            })}
            {(showTheme || languages.length > 0) && <CommandGroup>
              {showTheme && <CommandItem value="theme" onSelect={() => { setTheme(theme === 'dark' ? 'light' : 'dark'); close() }}>
                {theme === 'dark' ? <Sun /> : <Moon />} {toggle}
              </CommandItem>}
              {languages.map(l => <CommandItem key={l.code} value={l.code} onSelect={() => { void setLanguage(l.code); close() }}>
                <Languages /> <span lang={l.code}>{l.native}</span>
              </CommandItem>)}
            </CommandGroup>}
            {busy ? <p role="status" className="p-3 text-sm text-ink3">{tc('loading')}</p>
              : !pages.length && !hits.length && !number && !showTheme && !languages.length &&
                <p className="p-4 text-sm break-words text-ink2">{t('palette.empty', { q })}</p>}
            {archive && <CommandItem value="archive" onSelect={() => go('/gazettes?type=all&q=' + encodeURIComponent(q))}>
              <FileText /> <span className="truncate">{t('palette.searchGazettes')} · {q}</span>
            </CommandItem>}
          </CommandList>
          <div className="hidden flex-wrap gap-4 border-t border-line px-4 py-2 font-mono text-[11px] text-ink3 sm:flex">
            <span>{t('palette.hintNavigate')}</span><span>{t('palette.hintOpen')}</span><span>{t('palette.hintClose')}</span>
          </div>
        </Command>
      </DialogContent>
    </Dialog>
  )
}
