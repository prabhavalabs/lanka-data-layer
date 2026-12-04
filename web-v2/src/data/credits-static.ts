// The parts of the Credits page that no registry or API describes: the official gazette publisher, the map and tile providers,
// the tools we credit by name, and hosting. Everything else on the page is generated (see scripts/build-credits.mjs and the API).
import { ARCHIVE_URL, GOVERNMENT_PRINTER_URL, REPO_URL } from '@/lib/legal'

export type Licence = { label: string; url?: string }
export type StaticEntry = {
  id: string
  name: string
  /** the English licence line; with `prose` set, the shown text comes from the `credits` namespace: `static.<id>.what` always, plus `licence`, `note`, `link` as flagged */
  licence: Licence
  /** the credit line, verbatim, when the licence asks for one (never translated) */
  attribution?: string
  link: { label: string; href: string }
  /** which of the optional prose keys exist for this entry */
  prose: { licence?: boolean; note?: boolean; link?: boolean }
}

export const CC_BY_4 = { label: 'CC BY 4.0', url: 'https://creativecommons.org/licenses/by/4.0/' } satisfies Licence
export const ODBL = { label: 'ODbL 1.0', url: 'https://opendatacommons.org/licenses/odbl/1-0/' } satisfies Licence

/** Official Sri Lankan publishers the registry does not carry as a source, because the gazettes come through the civic record. */
export const OFFICIAL_EXTRA: StaticEntry[] = [
  {
    id: 'govt-printer',
    name: 'Department of Government Printing',
    licence: { label: 'Official text, outside copyright (Intellectual Property Act No. 36 of 2003, s. 8(b))' },
    attribution: 'Department of Government Printing, Sri Lanka, documents.gov.lk',
    link: { label: 'documents.gov.lk', href: GOVERNMENT_PRINTER_URL },
    prose: { licence: true, note: true },
  },
]

export const MAPS: StaticEntry[] = [
  {
    id: 'openfreemap',
    name: 'OpenFreeMap',
    licence: { label: 'Free to use. Map data ODbL; OpenMapTiles schema CC BY 4.0', url: 'https://openfreemap.org/tos/' },
    attribution: 'OpenFreeMap © OpenMapTiles Data from OpenStreetMap',
    link: { label: 'openfreemap.org', href: 'https://openfreemap.org' },
    prose: { licence: true },
  },
  {
    id: 'osm',
    name: 'OpenStreetMap contributors',
    licence: ODBL,
    attribution: '© OpenStreetMap contributors',
    link: { label: 'openstreetmap.org/copyright', href: 'https://www.openstreetmap.org/copyright' },
    prose: { note: true },
  },
  {
    id: 'maplibre',
    name: 'MapLibre GL JS',
    licence: { label: 'BSD-3-Clause', url: 'https://opensource.org/license/bsd-3-clause' },
    link: { label: 'maplibre.org', href: 'https://maplibre.org' },
    prose: {},
  },
]

/** Credited by name: the interface kit and the platform's own code, which `package.json` cannot show. */
export const SOFTWARE_EXTRA: StaticEntry[] = [
  {
    id: 'shadcn',
    name: 'shadcn/ui',
    licence: { label: 'MIT', url: 'https://opensource.org/license/mit' },
    link: { label: 'ui.shadcn.com', href: 'https://ui.shadcn.com' },
    prose: {},
  },
  {
    id: 'ldl',
    name: 'Lanka Data Layer',
    licence: { label: 'MIT', url: 'https://opensource.org/license/mit' },
    link: { label: 'Source code on GitHub', href: REPO_URL },
    prose: { note: true, link: true },
  },
]

export const HOSTING: StaticEntry[] = [
  {
    id: 'github-archive',
    name: 'GitHub: the gazette archive',
    licence: { label: 'Official texts, outside copyright (Intellectual Property Act No. 36 of 2003, s. 8(b))' },
    link: { label: 'github.com/lanka-data-layer/archive-gazettes', href: ARCHIVE_URL },
    prose: { licence: true, note: true },
  },
  {
    id: 'server',
    name: 'Our server',
    licence: { label: 'Code MIT; metadata CC BY 4.0', url: CC_BY_4.url },
    link: { label: 'Source code', href: REPO_URL },
    prose: { licence: true, link: true },
  },
]
