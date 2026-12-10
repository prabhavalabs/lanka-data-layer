// credits strings (English source). Add keys here first; si and ta must mirror them.
const credits = {
  tabs: {
    all: 'All',
    official: 'Official',
    international: 'International',
    community: 'Community',
    portraits: 'Portraits',
    maps: 'Maps',
    software: 'Software',
    hosting: 'Hosting',
  },
  header: {
    eyebrow: 'Credits and sources',
    title: 'Everything here was made by someone. Here is who.',
    lead: 'Lanka Data Layer republishes work by public institutions, researchers, mapmakers, photographers and open-source developers. We credit them because their licences ask us to, because you should be able to judge a number by where it came from, and because it is the right thing to do.',
    howToRead: 'Each entry gives the publisher, what we use, the licence, the credit line to use if you reuse it, and a link to the original. How we handle rights and privacy is in the <1>Terms</1>.',
    translationNote: 'The Sinhala and Tamil versions of this site are machine-translated and have not been reviewed by a person. If you find a mistake, please <1>report a correction</1>.',
    stats: {
      sources: 'Sources in use',
      portraits: 'Portraits credited',
      packages: 'Open-source packages',
      updated: 'Last updated',
    },
  },
  filter: {
    label: 'Filter credits',
    category: 'Category',
    searchLabel: 'Search credits by publisher, dataset, licence or credit line',
    searchPlaceholder: 'Search publisher, dataset, licence',
    clear: 'Clear search',
    planned: 'Planned sources ({{count}})',
    plannedAria_one: 'Also show {{count}} planned source',
    plannedAria_other: 'Also show {{count}} planned sources',
    results_one: '{{count}} result for {{query}}',
    results_other: '{{count}} results for {{query}}',
    nothingTitle: 'Nothing matches “{{query}}”.',
    nothingHint: 'Try a publisher’s name, a dataset, or a licence such as “CC BY”.',
  },
  badge: { inUse: 'In use', planned: 'Planned' },
  entry: {
    licence: 'Licence',
    creditAs: 'Credit as',
    copy: 'Copy',
    copied: 'Copied',
    copyAria: 'Copy the credit line',
    copiedAria: 'Credit line copied',
    andMore: 'and {{count}} more',
  },
  licenceStatus: {
    open: 'Open',
    attribution: 'Open with attribution',
    permission_unclear: 'Permission unclear',
    restricted: 'Restricted: link only',
  },
  licenceName: {
    publicDomain: 'Public domain',
    unstated: 'No reuse licence stated',
    nasa: 'NASA open data policy',
    gdacs: 'GDACS terms of use',
    un: 'UN terms of use',
    imf: 'IMF copyright and terms',
    gtfs: 'GTFS licence not stated',
    terms: '{{name}} terms',
    licence: '{{name}} licence',
  },
  sections: {
    official: {
      title: 'Official Sri Lankan sources',
      intro: 'The institutions that publish the records and statistics we rely on: the Government Printer for gazettes, and the departments, ministries and commissions for the numbers. Most state no reuse licence, so we credit them in full, link to the original, and remove a dataset if its publisher asks.',
    },
    international: {
      title: 'International and open datasets',
      intro: 'Global and regional datasets that carry open licences, such as OpenStreetMap, OCHA boundaries and WorldPop. Each asks for the credit shown on its card.',
    },
    community: {
      title: 'Community compilations',
      intro: 'Open-source projects that collect Sri Lankan official data into tidy files. The facts belong to the original publisher; we credit the compiler as well.',
    },
    portraits: {
      title: 'Portraits',
      intro: 'Photographs of office holders on the Government page, from Wikimedia Commons. We keep only images under licences that allow reuse, and credit the artist on every one. This table is built from the live record. Members of Parliament with no such photo are shown with the official photo the Parliament of Sri Lanka publishes on parliament.lk: those are © Parliament of Sri Lanka, all rights reserved, with no reuse licence, and are credited “Photo: Parliament of Sri Lanka” on each person’s page.',
    },
    maps: {
      title: 'Maps and tiles',
      intro: 'The basemap behind every map, and the library that draws it. The attribution also appears in the corner of each map.',
    },
    software: {
      title: 'Software and fonts',
      intro: 'Lanka Data Layer is built on open-source software. These are the main libraries and fonts, with the licence each declares.',
    },
    hosting: {
      title: 'Hosting and archive',
      intro: 'Where the record lives. GitHub hosts the public archive as a reference copy, not as the official source.',
    },
  },
  software: {
    fonts: 'Fonts',
    fontsNote: 'Self-hosted from our own server: your browser asks no font service for them.',
    fontsLazy: 'Noto Sans Sinhala and Noto Sans Tamil are downloaded only when you choose Sinhala or Tamil.',
    libraries: 'Libraries in the website',
    librariesNote: 'Shipped to your browser.',
    tools: 'Build tools',
    toolsNote: 'Used to build the site; not shipped.',
    seePackage: 'see package',
    footnote: 'This is the list of direct dependencies, generated from <1>package.json</1> with the licence each package declares. The complete list, with every transitive dependency, is in the repository’s lockfiles.',
  },
  portraits: {
    error: 'The portrait credits are read from the live record, which cannot be reached right now. Try again shortly.',
    none: 'No portrait matches “{{query}}”.',
    sample: 'The live record is not reachable, so these rows are bundled sample values.',
    tableLabel: 'Portrait credits',
    person: 'Person',
    artist: 'Artist or photographer',
    artistShort: 'Artist',
    licence: 'Licence',
    source: 'Source',
    sourceFor: 'for the portrait of {{name}} (opens in a new tab)',
    na: 'n/a',
    without_one: '{{count}} person has no portrait under a licence we can credit, so the site shows initials instead.',
    without_other: '{{count}} people have no portrait under a licence we can credit, so the site shows initials instead.',
  },
  transparency: {
    eyebrow: 'Transparency',
    title: 'How this record is made',
    collect: {
      title: 'How we collect it',
      body: 'Automated harvesting of public pages and files, at a polite pace, from the publisher’s own site. We read what the publisher shows to everyone and respect what it asks of crawlers. Nothing is taken from behind a login.',
    },
    stored: {
      title: 'What is stored where',
      body: 'Our server keeps the database: dataset metadata, the text extracted from documents so you can search it, and the civic structure built from it. The GitHub archive holds the gazette PDFs themselves, as a public <1>reference copy</1>.',
    },
    verify: {
      title: 'Anyone can verify a file',
      body: 'Each archived PDF is published with its SHA-256 checksum. Download a file, compute its checksum, and compare: if they match, it is the file we archived, byte for byte.',
    },
    official: {
      title: 'A faithful copy, not the official version',
      body: 'The authoritative gazette is the one the Department of Government Printing publishes at <1>documents.gov.lk</1>. Our extracted text can contain errors, so quote from the PDF.',
    },
    takedown: {
      title: 'Corrections and takedowns',
      body: 'If something is wrong, or you hold rights in it, tell us. Requests are handled under the <1>Terms</1>: what we can and cannot remove, and how fast we reply.',
    },
  },
  footer: {
    text: 'Compiled metadata is released under <1/>. {{operator}} operates the service. See the <2>licensing terms</2>.',
  },
  static: {
    'govt-printer': {
      what: 'Gazettes (extraordinary and weekly): who holds which ministry and when, and the text of every notice.',
      licence: 'Official text, outside copyright (Intellectual Property Act No. 36 of 2003, s. 8(b))',
      note: 'The authoritative version of every gazette is the one the Government Printer publishes.',
    },
    openfreemap: {
      what: 'The basemap: vector tiles, styles and map-label fonts, loaded by your browser from tiles.openfreemap.org.',
      licence: 'Free to use. Map data ODbL; OpenMapTiles schema CC BY 4.0',
    },
    osm: {
      what: 'The roads, places and boundaries behind the basemap, and the OpenStreetMap-derived layers in our catalogue.',
      note: 'Data that redistributes OpenStreetMap geometry stays under ODbL (share-alike).',
    },
    maplibre: { what: 'Draws the maps in your browser.' },
    shadcn: { what: 'The interface components (buttons, tabs, cards, dialogs), copied into our code and built on Radix UI.' },
    ldl: {
      what: 'The platform itself: the data engine, the API and this website.',
      note: 'The full list of Rust and JavaScript dependencies, with versions, is in the repository: Cargo.lock and pnpm-lock.yaml.',
      link: 'Source code on GitHub',
    },
    'github-archive': {
      what: 'A public reference copy of each gazette PDF, one release asset per file, each verified by its SHA-256 checksum. The site links to these files.',
      licence: 'Official texts, outside copyright (Intellectual Property Act No. 36 of 2003, s. 8(b))',
      note: 'A faithful copy, not the official source. GitHub is operated from the USA.',
    },
    server: {
      what: 'The database (dataset metadata, extracted text for search, the civic structure), the API and this website. Prabhava Labs runs it.',
      licence: 'Code MIT; metadata CC BY 4.0',
      link: 'Source code',
    },
  },
}

export default credits
