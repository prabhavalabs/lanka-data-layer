import { BookOpen, Car, Database, FileText, Globe, HeartPulse, House, KeyRound, Landmark, Library, Map, MapPin, MessageCircleQuestion, Scale, Terminal, TrendingUp } from 'lucide-react'

export const home = { to: '/', label: 'nav.home', icon: House } as const
export const explore = { to: '/explore', label: 'nav.explore', icon: Map } as const
export const menus = [
  { label: 'nav.data', links: [
    { to: '/ask', label: 'palette.ask', icon: MessageCircleQuestion },
    { to: '/data', label: 'footer.dataCatalogue', icon: Database },
    { to: '/area/LK11', label: 'footer.areaProfiles', icon: MapPin },
    { to: '/economy', label: 'palette.economy', icon: TrendingUp },
    { to: '/homes', label: 'palette.homes', icon: KeyRound },
    { to: '/vehicle-tax', label: 'palette.vehicleTax', icon: Car },
  ] },
  { label: 'nav.records', links: [
    { to: '/government', label: 'nav.government', icon: Landmark },
    { to: '/finances', label: 'palette.publicFinances', icon: Library },
    { to: '/gazettes', label: 'nav.gazettes', icon: FileText },
  ] },
  { label: 'nav.resources', links: [
    { to: '/developers', label: 'nav.developers', icon: Terminal },
    { to: '/glossary', label: 'footer.glossary', icon: BookOpen },
    { to: '/credits', label: 'footer.credits', icon: Globe },
    { to: '/status', label: 'footer.status', icon: HeartPulse },
    { to: '/terms', label: 'footer.terms', icon: Scale },
  ] },
] as const
export const destinations = [home, explore, ...menus.flatMap(({ links }) => [...links])] as const

export function isCurrent(path: string, to: string) {
  if (to === '/government' && path.startsWith('/people/')) return true
  return path === to || (to !== '/' && path.startsWith('/' + to.split('/')[1] + '/'))
}
