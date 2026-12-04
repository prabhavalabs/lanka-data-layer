// Language extras: the first-visit hint, the notice on the legal pages, and the glossary page (/glossary).
const i18n = {
  hint: {
    dismiss: 'Dismiss',
  },
  legal: {
    body: 'This is a translation to help you read. If it differs from the English version, the English version applies.',
    readEnglish: 'Read the English version',
    glossary: 'See which word we use for which term',
  },
  glossary: {
    eyebrow: 'Glossary',
    title: 'The words we use',
    lead: 'Each idea has one word in Sinhala and one in Tamil, as Sri Lankan gazettes print it. The translations on this site use these words and no others.',
    search: 'Search the glossary',
    searchPlaceholder: 'A term in English, Sinhala or Tamil',
    results_one: '{{n}} term',
    results_other: '{{n}} terms',
    empty: 'No term matches “{{q}}”.',
    clear: 'Show all terms',
    cols: { term: 'Term', si: 'Sinhala', ta: 'Tamil', means: 'What it means' },
    legendTitle: 'How sure are we of each word?',
    marks: {
      read: 'Read in a gazette',
      official: 'Standard official usage, not yet checked against a gazette',
      unsure: 'Unsure: a native reviewer must confirm it',
      ours: 'Our own term',
    },
    needsReview: 'Needs a native reviewer',
    alt: { short: 'short', everyday: 'everyday', person: 'a person', also: 'also', board: 'board' },
    suggest: 'Suggest a better word',
    suggestFor: 'Suggest a better word for “{{term}}”',
    notice: 'The Sinhala and Tamil words are drafts. A native speaker reviews all of them before release.',
    notes: {
      spelling: 'ජනාධිපති and சனாதிபதி follow the gazette’s spelling. The press often writes ஜனாதிபதி; we use the gazette’s.',
      contested: '“Contested” must read as neutral. It must never suggest wrongdoing by a person.',
    },
  },
}

export default i18n
