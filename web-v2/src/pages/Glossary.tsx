import { Table, TableHeader, TableBody, TableRow, TableHead, TableCell } from '@/components/ui/table'
import { SearchField } from '@/components/common/SearchField'
import { ExternalLink } from 'lucide-react'
import { useMemo, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { Eyebrow } from '@/components/common/bits'
import { Button } from '@/components/ui/button'
import { GLOSSARY, type Alt, type Lg, type Mark, type Term } from '@/data/glossary'
import { useLang } from '@/i18n'
import { translationUrl } from '@/i18n/translate'
import { fmtInt } from '@/lib/format'
import { cn } from '@/lib/utils'

const GLYPH: Record<Mark, { char: string; cls: string }> = {
  read: { char: '✓', cls: 'text-ok' },
  official: { char: '◐', cls: 'text-ink3' },
  unsure: { char: '?', cls: 'text-warn' },
  ours: { char: '○', cls: 'text-brand-ink' },
}
const MARKS: Mark[] = ['read', 'official', 'unsure', 'ours']

function MarkGlyph({ mark }: { mark: Mark }) {
  const { t } = useTranslation('i18n')
  const g = GLYPH[mark]
  const label = t(`glossary.marks.${mark}`)
  return (
    <span role="img" aria-label={label} title={label} className={cn('inline-block w-4 shrink-0 text-center font-mono text-[13px] leading-none', g.cls)}>
      {g.char}
    </span>
  )
}

/** One word in one language, with how sure we are of it and any alternates the gazettes print. */
function Word({ lang, word, mark, alt }: { lang: 'si' | 'ta'; word: string; mark: Mark; alt?: Alt[] }) {
  const { t } = useTranslation('i18n')
  return (
    <div>
      <div className="flex items-baseline gap-2">
        <MarkGlyph mark={mark} />
        <span lang={lang} className="text-[15px] font-medium text-ink">
          {word}
        </span>
      </div>
      {alt?.map((a) => (
        <div key={a.word} className="mt-1 pl-6 text-[13px] text-ink2">
          <span>{t(`glossary.alt.${a.kind}`)}: </span>
          <span lang={lang}>{a.word}</span>
        </div>
      ))}
      {mark === 'unsure' && (
        <div className="mt-1.5 pl-6">
          <span className="inline-block rounded-full bg-warn-soft px-2 py-0.5 text-[11.5px] font-medium text-warn">{t('glossary.needsReview')}</span>
        </div>
      )}
    </div>
  )
}

const norm = (s: string) => s.toLocaleLowerCase()
const haystack = (t: Term) => norm([t.en, t.si, t.ta, ...(t.siAlt ?? []).map((a) => a.word), ...(t.taAlt ?? []).map((a) => a.word), t.means.en].join('\n'))

export default function Glossary() {
  const { t } = useTranslation('i18n')
  const { t: tc } = useTranslation()
  const lang = useLang()
  const [q, setQ] = useState('')
  const index = useMemo(() => GLOSSARY.map((term) => [term, haystack(term)] as const), [])
  const needle = norm(q.trim())
  const rows = needle ? index.filter(([, h]) => h.includes(needle)).map(([term]) => term) : GLOSSARY
  const meansLang: Lg = lang

  return (
    <div className="mx-auto max-w-[1240px] px-5 pt-28 pb-16 sm:px-8 sm:pt-32">
      <header className="max-w-[68ch]">
        <Eyebrow>{t('glossary.eyebrow')}</Eyebrow>
        <h1 className="t-h1 mt-5">{t('glossary.title')}</h1>
        <p className="t-lead mt-5 text-pretty">{t('glossary.lead')}</p>
        <p className="mt-4 text-[14.5px] leading-relaxed text-ink2">{t('glossary.notice')}</p>
      </header>

      <section aria-labelledby="gl-legend" className="mt-10">
        <h2 id="gl-legend" className="mb-3 text-sm font-medium text-ink">
          {t('glossary.legendTitle')}
        </h2>
        <ul className="grid gap-x-8 gap-y-2 text-[13.5px] text-ink2 sm:grid-cols-2">
          {MARKS.map((m) => (
            <li key={m} className="flex items-baseline gap-2">
              <MarkGlyph mark={m} />
              <span>{t(`glossary.marks.${m}`)}</span>
            </li>
          ))}
        </ul>
        <p className="mt-4 max-w-[68ch] text-[13.5px] text-ink3">{t('glossary.notes.spelling')}</p>
        <p className="mt-1.5 max-w-[68ch] text-[13.5px] text-ink3">{t('glossary.notes.contested')}</p>
      </section>

      <div className="mt-10 flex flex-wrap items-center justify-between gap-x-6 gap-y-3">
        <SearchField className="w-full sm:max-w-sm" value={q} onValueChange={setQ} label={t('glossary.search')} placeholder={t('glossary.searchPlaceholder')} />
        <p role="status" className="t-num text-sm text-ink2">
          {t('glossary.results', { count: rows.length, n: fmtInt(rows.length) })}
        </p>
      </div>

      {rows.length === 0 ? (
        <div className="surface mt-5 flex flex-wrap items-center justify-between gap-4 p-5">
          <p className="text-[15px] text-ink2">{t('glossary.empty', { q: q.trim() })}</p>
          <Button variant="outline" size="sm" onClick={() => setQ('')}>
            {t('glossary.clear')}
          </Button>
        </div>
      ) : (
        <div className="surface mt-5 overflow-hidden">
          <Table className="w-full border-collapse text-left max-md:block">
            <TableHeader className="max-md:hidden">
              <TableRow className="border-b border-line text-[12.5px] text-ink3">
                <TableHead scope="col" className="w-[24%] px-5 py-3 font-medium">
                  {t('glossary.cols.term')}
                </TableHead>
                <TableHead scope="col" className="w-[24%] px-3 py-3 font-medium">
                  {t('glossary.cols.si')}
                </TableHead>
                <TableHead scope="col" className="w-[24%] px-3 py-3 font-medium">
                  {t('glossary.cols.ta')}
                </TableHead>
                <TableHead scope="col" className="px-5 py-3 font-medium">
                  {t('glossary.cols.means')}
                </TableHead>
              </TableRow>
            </TableHeader>
            <TableBody className="max-md:block">
              {rows.map((term) => (
                <TableRow
                  key={term.id}
                  id={`term-${term.id}`}
                  className="scroll-mt-28 border-t border-line align-top first:border-t-0 target:bg-bg3 max-md:block max-md:space-y-3 max-md:px-4 max-md:py-4 md:[&>td]:py-4"
                >
                  <TableHead scope="row" lang="en" className="px-5 text-left text-[15px] font-medium text-ink max-md:block max-md:px-0 max-md:text-base">
                    {term.en}
                  </TableHead>
                  <TableCell className="px-3 max-md:block max-md:px-0">
                    <Word lang="si" word={term.si} mark={term.siMark} alt={term.siAlt} />
                  </TableCell>
                  <TableCell className="px-3 max-md:block max-md:px-0">
                    <Word lang="ta" word={term.ta} mark={term.taMark} alt={term.taAlt} />
                  </TableCell>
                  <TableCell className="px-5 max-md:block max-md:px-0">
                    <p lang={meansLang} className="text-sm leading-relaxed text-ink2">
                      {term.means[meansLang]}
                    </p>
                    <a
                      href={translationUrl(lang, `glossary/${term.id}`)}
                      target="_blank"
                      rel="noreferrer noopener"
                      title={t('glossary.suggestFor', { term: term.en })}
                      aria-label={t('glossary.suggestFor', { term: term.en })}
                      className="link-draw mt-2 inline-flex items-center gap-1.5 text-[13px] text-ink2 hover:text-ink"
                    >
                      {t('glossary.suggest')}
                      <ExternalLink className="size-3" aria-hidden />
                    </a>
                  </TableCell>
                </TableRow>
              ))}
            </TableBody>
          </Table>
        </div>
      )}
      <p className="mt-4 text-[13px] text-ink3">{tc('language.publicForm')}</p>
    </div>
  )
}
