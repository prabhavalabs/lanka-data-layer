import { createContext, lazy, Suspense, useContext, useEffect, useMemo, useState, type ReactNode } from 'react'

const SearchDialog = lazy(() => import('./SearchDialog'))
const Ctx = createContext<{ open: () => void }>({ open: () => {} })
export const useCommandPalette = () => useContext(Ctx)

export function CommandPaletteProvider({ children }: { children: ReactNode }) {
  const [open, setOpen] = useState(false)
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (!e.repeat && !e.isComposing && (e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 'k') {
        e.preventDefault()
        setOpen((o) => !o)
      }
    }
    window.addEventListener('keydown', onKey)
    return () => window.removeEventListener('keydown', onKey)
  }, [])

  const api = useMemo(() => ({ open: () => setOpen(true) }), [])
  return (
    <Ctx.Provider value={api}>
      {children}
      {open && <Suspense fallback={null}><SearchDialog close={() => setOpen(false)} /></Suspense>}
    </Ctx.Provider>
  )
}
