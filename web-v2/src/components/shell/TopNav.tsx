import { GitBranch as Github, Menu, Moon, Search, Sun } from 'lucide-react'
import { useEffect, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { Link, NavLink, useLocation } from 'react-router'
import { Kbd, Logo } from '@/components/common/bits'
import { Button } from '@/components/ui/button'
import { Dialog, DialogClose, DialogDescription, DialogTitle, DialogTrigger, ModalBody, ModalContent, ModalHeader } from '@/components/ui/dialog'
import { useLang } from '@/i18n'
import { useTheme } from '@/lib/hooks'
import { cn } from '@/lib/utils'
import { useCommandPalette } from './CommandPalette'
import { LanguageSwitcher } from './LanguageSwitcher'

const LINKS: readonly { to: string; key: 'explore' | 'areas' | 'data' | 'finances' | 'government' | 'gazettes' | 'developers'; match?: string }[] = [
  { to: '/explore', key: 'explore' },
  { to: '/area/LK11', key: 'areas', match: '/area' },
  { to: '/data', key: 'data' },
  { to: '/finances', key: 'finances' },
  { to: '/government', key: 'government' },
  { to: '/gazettes', key: 'gazettes' },
  { to: '/developers', key: 'developers' },
]

/** Glass top bar. Transparent over the hero, materialises and tightens once the page scrolls. */
export function TopNav({ overlay = false }: { overlay?: boolean }) {
  const [scrolled, setScrolled] = useState(false)
  const { t } = useTranslation('shell')
  const { t: tc } = useTranslation()
  const [theme, setTheme] = useTheme()
  const { open } = useCommandPalette()
  const { pathname } = useLocation()
  // six links no longer fit at 768px, and the Sinhala and Tamil labels are wider: the search field folds into its icon until xl
  const wideLabels = useLang() !== 'en'

  useEffect(() => {
    const on = () => setScrolled(window.scrollY > 12)
    on()
    window.addEventListener('scroll', on, { passive: true })
    return () => window.removeEventListener('scroll', on)
  }, [])

  const solid = scrolled || !overlay
  return (
    <header className="pointer-events-none fixed inset-x-0 top-0 z-50 px-3 pt-[max(10px,env(safe-area-inset-top))] sm:px-5">
      <div
        className={cn(
          'pointer-events-auto relative mx-auto flex h-[46px] items-center gap-1 rounded-[14px] pr-1.5 pl-3.5 transition-[max-width] duration-500 ease-[var(--ease-out)]',
          solid ? 'max-w-[1160px]' : 'max-w-[1320px]',
        )}
      >
        {/* material layer: fades and settles in rather than snapping */}
        <div
          aria-hidden
          className={cn(
            'glass absolute inset-0 rounded-[14px] transition-[opacity,transform] duration-300 ease-[var(--ease-out)]',
            solid ? 'opacity-100' : 'scale-[0.985] opacity-0',
          )}
        />
        <Link to="/" className="relative mr-3 rounded-md" aria-label={t('nav.homeLabel')}>
          <Logo />
        </Link>
        <nav className="relative hidden items-center lg:flex" aria-label={t('nav.primary')}>
          {LINKS.map((l) => {
            const active = pathname.startsWith(l.match ?? l.to)
            return (
              <NavLink
                key={l.to}
                to={l.to}
                className={cn('pressable rounded-lg px-3 py-1.5 text-[13.5px] font-medium', active ? 'bg-bg4/70 text-ink' : 'text-ink2 hover:text-ink')}
              >
                {t(`nav.${l.key}`)}
              </NavLink>
            )
          })}
        </nav>
        <div className="relative ml-auto flex items-center gap-1">
          <button
            type="button"
            onClick={open}
            className={cn(
              'pressable hidden h-8 w-[220px] items-center gap-2 rounded-lg border border-glass-line bg-bg3/50 px-2.5 text-[13px] text-ink3 hover:border-line2 hover:text-ink2',
              wideLabels ? 'xl:flex' : 'lg:flex',
            )}
          >
            <Search className="size-3.5" />
            <span className="flex-1 text-left">{t('nav.searchPlaceholder')}</span>
            <span className="flex gap-0.5">
              <Kbd>⌘</Kbd>
              <Kbd>K</Kbd>
            </span>
          </button>
          <Button variant="ghost" size="icon-sm" className={wideLabels ? 'xl:hidden' : 'lg:hidden'} onClick={open} aria-label={t('nav.search')}>
            <Search />
          </Button>
          <LanguageSwitcher />
          <Button variant="ghost" size="icon-sm" onClick={() => setTheme(theme === 'dark' ? 'light' : 'dark')} aria-label={theme === 'dark' ? tc('theme.toLight') : tc('theme.toDark')}>
            {theme === 'dark' ? <Sun /> : <Moon />}
          </Button>
          <Button variant="ghost" size="icon-sm" asChild className="hidden sm:inline-flex">
            <a href="https://github.com/prabhavalabs" target="_blank" rel="noreferrer" aria-label={t('nav.github')}>
              <Github />
            </a>
          </Button>
          {/* the menu below 1024px: a modal over the whole screen, the links at thumb size and the language choice at the foot */}
          <Dialog>
            <DialogTrigger asChild>
              <Button variant="ghost" size="icon-sm" className="lg:hidden" aria-label={t('nav.menu')}>
                <Menu />
              </Button>
            </DialogTrigger>
            <ModalContent size="full">
              <ModalHeader className="flex h-[62px] items-center py-0">
                <DialogTitle className="sr-only">{t('nav.menu')}</DialogTitle>
                <DialogDescription className="sr-only">{t('nav.menuDescription')}</DialogDescription>
                <DialogClose asChild>
                  <Link to="/" className="rounded-md" aria-label={t('nav.homeLabel')}>
                    <Logo />
                  </Link>
                </DialogClose>
              </ModalHeader>
              <ModalBody className="px-3 pb-3 sm:px-4">
                <nav className="mx-auto flex w-full max-w-[560px] flex-col" aria-label={t('nav.primary')}>
                  {[{ to: '/', key: 'home' as const, match: undefined }, ...LINKS].map((l) => {
                    const active = l.to === '/' ? pathname === '/' : pathname.startsWith(l.match ?? l.to)
                    return (
                      <DialogClose asChild key={l.to}>
                        <Link to={l.to} aria-current={active ? 'page' : undefined} className={cn('pressable rounded-xl px-3 py-3 text-[22px] font-semibold tracking-[-0.03em] active:bg-bg3', active ? 'bg-bg3 text-ink' : 'text-ink2 hover:text-ink')}>
                          {t(`nav.${l.key}`)}
                        </Link>
                      </DialogClose>
                    )
                  })}
                </nav>
              </ModalBody>
              <LanguageSwitcher variant="segments" className="mx-auto w-full max-w-[560px] shrink-0 border-t border-line pt-3 pb-4" />
            </ModalContent>
          </Dialog>
        </div>
      </div>
    </header>
  )
}
