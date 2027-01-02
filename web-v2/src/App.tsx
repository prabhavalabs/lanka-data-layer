import { lazy, Suspense, useLayoutEffect, useRef } from 'react'
import { useTranslation } from 'react-i18next'
import { Link, Navigate, Outlet, Route, Routes, useLocation } from 'react-router'
import { CommandPaletteProvider } from '@/components/shell/CommandPalette'
import { Footer } from '@/components/shell/Footer'
import { TopNav } from '@/components/shell/TopNav'
import { Button } from '@/components/ui/button'
import { Skeleton } from '@/components/ui/skeleton'
import { TooltipProvider } from '@/components/ui/tooltip'
import { LanguageHint } from '@/features/i18n/LanguageHint'
import { LangSync } from '@/i18n/LangSync'
import { TranslationNote } from '@/i18n/notes'
import { applyRouteDefaultTheme } from '@/lib/hooks'
import Landing from '@/pages/Landing'

const Explore = lazy(() => import('@/pages/Explore'))
const AreaProfile = lazy(() => import('@/pages/AreaProfile'))
const Catalogue = lazy(() => import('@/pages/Catalogue'))
const DatasetPage = lazy(() => import('@/pages/Dataset'))
const Finances = lazy(() => import('@/pages/Finances'))
const Economy = lazy(() => import('@/pages/Economy'))
const Homes = lazy(() => import('@/pages/Homes'))
const Ask = lazy(() => import('@/pages/Ask'))
const VehicleTax = lazy(() => import('@/pages/VehicleTax'))
const Government = lazy(() => import('@/pages/Government'))
const Gazettes = lazy(() => import('@/pages/Gazettes'))
const Person = lazy(() => import('@/pages/Person'))
const Developers = lazy(() => import('@/pages/Developers'))
const DeveloperErrors = lazy(() => import('@/pages/DeveloperErrors'))
const SharedMap = lazy(() => import('@/pages/SharedMap'))
const Credits = lazy(() => import('@/pages/Credits'))
const Terms = lazy(() => import('@/pages/Terms'))
const Privacy = lazy(() => import('@/pages/Privacy'))
const Status = lazy(() => import('@/pages/Status'))
const Glossary = lazy(() => import('@/pages/Glossary'))
const EmbedMap = lazy(() => import('@/pages/SharedMap').then((m) => ({ default: m.EmbedMap })))

function PageFallback() {
  return (
    <main id="main" aria-busy className="mx-auto max-w-[1240px] px-5 pt-28 sm:px-8 sm:pt-32">
      <Skeleton className="h-10 w-72 max-w-full" />
      <Skeleton className="mt-4 h-5 w-[min(520px,90%)]" />
      <Skeleton className="mt-10 h-72 w-full" />
    </main>
  )
}

function Shell() {
  const { pathname, hash } = useLocation()
  const main = useRef<HTMLElement>(null)
  const previous = useRef(pathname)
  const { t } = useTranslation('shell')
  const immersive = pathname.startsWith('/explore') || pathname.startsWith('/m/')
  useLayoutEffect(() => {
    const changed = previous.current !== pathname
    previous.current = pathname
    if (!changed || immersive || matchMedia('(prefers-reduced-motion: reduce)').matches) return
    const animation = main.current?.animate([{ opacity: 0.8 }, { opacity: 1 }], { duration: 150, easing: 'ease-out' })
    return () => animation?.cancel()
  }, [pathname, immersive])
  useLayoutEffect(() => applyRouteDefaultTheme(pathname), [pathname])
  useLayoutEffect(() => {
    document.documentElement.toggleAttribute('data-immersive', immersive)
  }, [immersive])
  useLayoutEffect(() => {
    if (!hash) {
      window.scrollTo(0, 0)
      return
    }
    // A deep link can arrive before the route chunk or its data.
    const scroll = () => {
      const target = document.getElementById(hash.slice(1))
      target?.scrollIntoView()
      return !!target
    }
    if (scroll()) return
    const observer = new MutationObserver(() => {
      if (scroll()) observer.disconnect()
    })
    observer.observe(document.getElementById('root')!, { childList: true, subtree: true })
    const timeout = window.setTimeout(() => observer.disconnect(), 15000)
    return () => {
      observer.disconnect()
      window.clearTimeout(timeout)
    }
  }, [pathname, hash])
  return (
    <>
      <a href="#main" className="sr-only focus:not-sr-only focus:fixed focus:top-3 focus:left-3 focus:z-[100] focus:rounded-lg focus:bg-ink focus:px-3 focus:py-2 focus:text-bg">
        {t('skipToContent')}
      </a>
      <TopNav overlay={pathname === '/' || immersive} />
      <LanguageHint />
      <Suspense fallback={<PageFallback />}>
        <main id="main" ref={main} className={immersive ? undefined : 'min-h-svh'}>
          <Outlet />
        </main>
        {!immersive && <TranslationNote />}
        {!immersive && <Footer />}
      </Suspense>
    </>
  )
}

function NotFound() {
  const { t } = useTranslation('common')
  const { t: shell } = useTranslation('shell')
  return (
    <section className="mx-auto max-w-xl px-5 pt-32 text-center">
      <p className="font-mono text-sm text-ink3">404</p>
      <h1 className="mt-3 mb-6 text-3xl font-semibold">{t('error.notFound')}</h1>
      <Button asChild><Link to="/">{shell('nav.home')}</Link></Button>
    </section>
  )
}

export function App() {
  return (
    <TooltipProvider>
      <LangSync />
      <CommandPaletteProvider>
        <Routes>
          <Route
            path="embed/m/:id"
            element={
              <Suspense fallback={null}>
                <EmbedMap />
              </Suspense>
            }
          />
          <Route element={<Shell />}>
            <Route index element={<Landing />} />
            <Route path="explore" element={<Explore />} />
            <Route path="m/:id" element={<SharedMap />} />
            <Route path="area/:pcode" element={<AreaProfile />} />
            <Route path="data" element={<Catalogue />} />
            <Route path="data/:id" element={<DatasetPage />} />
            <Route path="finances" element={<Finances />} />
            <Route path="economy" element={<Economy />} />
            <Route path="homes" element={<Homes />} />
            <Route path="ask" element={<Ask />} />
            <Route path="ask/:topic" element={<Ask />} />
            <Route path="vehicle-tax" element={<VehicleTax />} />
            <Route path="government" element={<Government />} />
            <Route path="gazettes" element={<Gazettes />} />
            <Route path="people" element={<Navigate to="/government" replace />} />
            <Route path="people/:key" element={<Person />} />
            <Route path="developers" element={<Developers />} />
            <Route path="developers/errors" element={<DeveloperErrors />} />
            <Route path="credits" element={<Credits />} />
            <Route path="terms" element={<Terms />} />
            <Route path="privacy" element={<Privacy />} />
            <Route path="status" element={<Status />} />
            <Route path="glossary" element={<Glossary />} />
            <Route path="takedown" element={<Navigate to="/terms#takedown" replace />} />
            <Route path="*" element={<NotFound />} />
          </Route>
        </Routes>
      </CommandPaletteProvider>
    </TooltipProvider>
  )
}
