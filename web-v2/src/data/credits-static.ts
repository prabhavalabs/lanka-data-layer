// The parts of the Credits page that no registry or API describes: the official gazette publisher, the map and tile providers,
// the tools we credit by name, and hosting. Everything else on the page is generated (see scripts/build-credits.mjs and the API).
import { ARCHIVE_URL, GOVERNMENT_PRINTER_URL, REPO_URL } from '@/lib/legal'

export type Licence = { label: string; url?: string }
export type StaticEntry = {
  id: string
  name: string
  /** what we use it for */
  what: string
  licence: Licence
  /** the credit line, verbatim, when the licence asks for one */
  attribution?: string
  link: { label: string; href: string }
  note?: string
}

export const CC_BY_4 = { label: 'CC BY 4.0', url: 'https://creativecommons.org/licenses/by/4.0/' } satisfies Licence
export const ODBL = { label: 'ODbL 1.0', url: 'https://opendatacommons.org/licenses/odbl/1-0/' } satisfies Licence

/** Official Sri Lankan publishers the registry does not carry as a source, because the gazettes come through the civic record. */
export const OFFICIAL_EXTRA: StaticEntry[] = [
  {
    id: 'govt-printer',
    name: 'Department of Government Printing',
    what: 'Gazettes (extraordinary and weekly): who holds which ministry and when, and the text of every notice.',
    licence: { label: 'Official text, outside copyright (Intellectual Property Act No. 36 of 2003, s. 8(b))' },
    attribution: 'Department of Government Printing, Sri Lanka, documents.gov.lk',
    link: { label: 'documents.gov.lk', href: GOVERNMENT_PRINTER_URL },
    note: 'The authoritative version of every gazette is the one the Government Printer publishes.',
  },
]

export const MAPS: StaticEntry[] = [
  {
    id: 'openfreemap',
    name: 'OpenFreeMap',
    what: 'The basemap: vector tiles, styles and map-label fonts, loaded by your browser from tiles.openfreemap.org.',
    licence: { label: 'Free to use. Map data ODbL; OpenMapTiles schema CC BY 4.0', url: 'https://openfreemap.org/tos/' },
    attribution: 'OpenFreeMap © OpenMapTiles Data from OpenStreetMap',
    link: { label: 'openfreemap.org', href: 'https://openfreemap.org' },
  },
  {
    id: 'osm',
    name: 'OpenStreetMap contributors',
    what: 'The roads, places and boundaries behind the basemap, and the OpenStreetMap-derived layers in our catalogue.',
    licence: ODBL,
    attribution: '© OpenStreetMap contributors',
    link: { label: 'openstreetmap.org/copyright', href: 'https://www.openstreetmap.org/copyright' },
    note: 'Data that redistributes OpenStreetMap geometry stays under ODbL (share-alike).',
  },
  {
    id: 'maplibre',
    name: 'MapLibre GL JS',
    what: 'Draws the maps in your browser.',
    licence: { label: 'BSD-3-Clause', url: 'https://opensource.org/license/bsd-3-clause' },
    link: { label: 'maplibre.org', href: 'https://maplibre.org' },
  },
]

/** Credited by name: the interface kit and the platform's own code, which `package.json` cannot show. */
export const SOFTWARE_EXTRA: StaticEntry[] = [
  {
    id: 'shadcn',
    name: 'shadcn/ui',
    what: 'The interface components (buttons, tabs, cards, dialogs), copied into our code and built on Radix UI.',
    licence: { label: 'MIT', url: 'https://opensource.org/license/mit' },
    link: { label: 'ui.shadcn.com', href: 'https://ui.shadcn.com' },
  },
  {
    id: 'ldl',
    name: 'Lanka Data Layer',
    what: 'The platform itself: the data engine, the API and this website.',
    licence: { label: 'MIT', url: 'https://opensource.org/license/mit' },
    link: { label: 'Source code on GitHub', href: REPO_URL },
    note: 'The full list of Rust and JavaScript dependencies, with versions, is in the repository: Cargo.lock and pnpm-lock.yaml.',
  },
]

export const HOSTING: StaticEntry[] = [
  {
    id: 'github-archive',
    name: 'GitHub: the gazette archive',
    what: 'A public reference copy of each gazette PDF, one release asset per file, each verified by its SHA-256 checksum. The site links to these files.',
    licence: { label: 'Official texts, outside copyright (Intellectual Property Act No. 36 of 2003, s. 8(b))' },
    link: { label: 'github.com/lanka-data-layer/archive-gazettes', href: ARCHIVE_URL },
    note: 'A faithful copy, not the official source. GitHub is operated from the USA.',
  },
  {
    id: 'server',
    name: 'Our server',
    what: 'The database (dataset metadata, extracted text for search, the civic structure), the API and this website. Prabhava Labs runs it.',
    licence: { label: 'Code MIT; metadata CC BY 4.0', url: CC_BY_4.url },
    link: { label: 'Source code', href: REPO_URL },
  },
]
