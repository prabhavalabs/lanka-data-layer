import { Kbd } from '@/components/ui/kbd'
import { ChevronDown, GitBranch as Github, Menu, Moon, Search, Sun } from 'lucide-react'
import { useEffect, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { Link, useLocation } from 'react-router'
import { Logo } from '@/components/common/bits'
import { Button } from '@/components/ui/button'
import { Dialog, DialogClose, DialogDescription, DialogTitle, DialogTrigger, ModalBody, ModalContent, ModalHeader } from '@/components/ui/dialog'
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuTrigger } from '@/components/ui/dropdown-menu'
import { destinations, explore, isCurrent, menus } from './navigation'
import { useTheme } from '@/lib/hooks'
import { cn } from '@/lib/utils'
import { useCommandPalette } from './CommandPalette'
import { LanguageSwitcher } from './LanguageSwitcher'

export function TopNav({ overlay = false }: { overlay?: boolean }) {
  const [scrolled, setScrolled] = useState(false)
  const { t } = useTranslation('shell')
  const { t: tc } = useTranslation()
  const [theme, setTheme] = useTheme()
  const { open } = useCommandPalette()
  const { pathname } = useLocation()
  useEffect(() => {
    const on = () => setScrolled(window.scrollY > 12)
    on()
    window.addEventListener('scroll', on, { passive: true })
    return () => window.removeEventListener('scroll', on)
  }, [])

  const solid = scrolled || !overlay
  return (
    <header className="pointer-events-none fixed inset-x-0 top-0 z-50 px-3 pt-[max(10px,env(safe-area-inset-top))] sm:px-5">
      <div className="pointer-events-auto relative mx-auto flex h-12 max-w-[1160px] items-center gap-1 rounded-[14px] pr-1.5 pl-3.5">
        {/* material layer: fades and settles in rather than snapping */}
        <div
          aria-hidden
          className={cn(
            'glass absolute inset-0 rounded-[14px] transition-[opacity,transform] duration-300 ease-[var(--ease-out)]',
            solid ? 'opacity-100' : 'scale-[0.985] opacity-0',
          )}
        />
        <Link to="/" className="relative mr-3 rounded-md" aria-label={t('nav.homeLabel')}>
          <Logo className="whitespace-nowrap max-[380px]:[&>span]:hidden" />
        </Link>
        <nav className="relative hidden items-center gap-1 lg:flex" aria-label={t('nav.primary')}>
          <Button asChild size="sm" variant="ghost" className="aria-[current]:bg-bg4 aria-[current]:text-ink">
            <Link to={explore.to} aria-current={pathname === explore.to ? 'page' : undefined}>{t(explore.label)}</Link>
          </Button>
          {menus.map(({ label, links }) => (
            <DropdownMenu key={label} modal={false}>
              <DropdownMenuTrigger asChild>
                <Button size="sm" variant="ghost" className={cn(
                  'group gap-1.5 rounded-lg aria-expanded:bg-bg3',
                  links.some(({ to }) => isCurrent(pathname, to)) && 'bg-bg4/70 text-ink',
                )}>
                  {t(label)}
                  <ChevronDown className="size-3.5 text-ink3 transition-transform group-aria-expanded:rotate-180" />
                </Button>
              </DropdownMenuTrigger>
              <DropdownMenuContent className="min-w-52">
                {links.map(({ to, label, icon: Icon }) => (
                  <DropdownMenuItem key={to} asChild className="h-auto min-h-10 py-2 aria-[current]:text-brand-ink">
                    <Link to={to} aria-current={isCurrent(pathname, to) ? 'page' : undefined}>
                      <Icon /> {t(label)}
                    </Link>
                  </DropdownMenuItem>
                ))}
              </DropdownMenuContent>
            </DropdownMenu>
          ))}
        </nav>
        <div className="relative ml-auto flex items-center gap-1">
          <Button
            variant="outline" size="sm" onClick={open} aria-label={t('nav.search')} aria-keyshortcuts="Meta+k Control+k"
            className="hidden w-56 justify-start rounded-lg border-glass-line bg-bg3/50 px-2.5 text-ink3 xl:inline-flex"
          >
            <Search className="size-3.5" />
            <span className="flex-1 truncate text-left">{t('nav.searchPlaceholder')}</span>
            <span className="flex gap-0.5"><Kbd>⌘</Kbd><Kbd>K</Kbd></span>
          </Button>
          <Button variant="ghost" size="icon-sm" className="xl:hidden" onClick={open} aria-label={t('nav.search')}>
            <Search />
          </Button>
          <LanguageSwitcher />
          <Button variant="ghost" size="icon-sm" onClick={() => setTheme(theme === 'dark' ? 'light' : 'dark')} aria-label={theme === 'dark' ? tc('theme.toLight') : tc('theme.toDark')}>
            {theme === 'dark' ? <Sun /> : <Moon />}
          </Button>
          <Button variant="ghost" size="icon-sm" asChild className="hidden sm:inline-flex">
            <a href="https://github.com/prabhavalabs/lanka-data-layer" target="_blank" rel="noreferrer" aria-label={t('nav.github')}>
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
                  {destinations.map(({ to, label, icon: Icon }) => (
                    <DialogClose asChild key={to}>
                      <Link to={to} aria-current={isCurrent(pathname, to) ? 'page' : undefined}
                        className="pressable flex min-h-12 items-center gap-3 rounded-xl px-3 py-2 text-base font-medium text-ink2 hover:bg-bg3 aria-[current]:bg-bg3 aria-[current]:text-ink">
                        <Icon className="size-4 shrink-0" /> {t(label)}
                      </Link>
                    </DialogClose>
                  ))}
                  <a href="https://github.com/prabhavalabs/lanka-data-layer" target="_blank" rel="noreferrer" className="flex min-h-12 items-center gap-3 px-3 text-ink2">
                    <Github className="size-4" /> {t('nav.github')}
                  </a>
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
