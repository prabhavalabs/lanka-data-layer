import { Skeleton } from '@/components/ui/skeleton'
import { Button } from '@/components/ui/button'
import { ArrowUpRight, Check, Copy } from 'lucide-react'
import { useTranslation } from 'react-i18next'
import { Link } from 'react-router'
import { FILE_LANGS, type Gazette, type GazetteFileFull, type GazetteFull, useGazette } from '@/api/gazettes'
import { SampleMark, SwapLabel } from '@/components/common/bits'
import { Badge } from '@/components/ui/badge'
import { DetailModal } from '@/components/ui/dialog'
import { useLocalizedText } from '@/i18n/localized'
import { fmtDate } from '@/lib/format'
import { useCopy, useLast } from '@/lib/hooks'
import { CORRECTION_URL, GOVERNMENT_PRINTER_URL } from '@/lib/legal'
import { FileLinks, NATIVE, useSize } from './FileLinks'
import { useKindLabel } from './kinds'
import { WhyButton } from './PrivacyNote'
import { useTypeName } from './TypeTabs'
import { DocTitle } from './titles'

const shortSha = (h: string) => ({ head: h.slice(0, 10), tail: h.slice(-6) })

/** One file's SHA-256, shortened, with the whole value in the title and the label and a button to copy it. */
function Sha({ f }: { f: GazetteFileFull }) {
  const { t } = useTranslation('gazettes')
  const { t: tc } = useTranslation()
  const [copied, copy] = useCopy()
  const sha = f.sha256
  if (!sha) return <span className="text-ink3">{t('detail.shaNone')}</span>
  return (
    <span className="inline-flex min-w-0 items-center gap-1.5">
      <code title={sha} aria-label={`${t('detail.sha256')} ${sha}`} className="t-num font-mono text-[12px] text-ink">
        {t('detail.shaShown', shortSha(sha))}
      </code>
      <Button variant="inline"
        type="button"
        onClick={() => copy(sha)}
        aria-label={t('detail.shaCopy', { language: NATIVE[f.lang] })}
        title={sha}
        className="pressable inline-flex min-h-8 items-center gap-1 rounded-md px-1.5 text-[12px] text-ink3 hover:bg-bg3 hover:text-ink"
      >
        {copied ? <Check className="size-3.5" aria-hidden /> : <Copy className="size-3.5" aria-hidden />}
        <SwapLabel on={copied} off={tc('copy')} onLabel={tc('copied')} />
      </Button>
      <span className="sr-only" aria-live="polite">
        {copied ? t('detail.shaCopied') : ''}
      </span>
    </span>
  )
}

/** The pages, size and SHA-256 of each file, and the start of the text of a gazette that is not title-only (plain text, never markup). */
function Facts({ g }: { g: GazetteFull }) {
  const { t } = useTranslation('gazettes')
  const size = useSize()
  const files = FILE_LANGS.map((l) => g.files.find((f) => f.lang === l)).filter((f): f is GazetteFileFull => !!f && f.status === 'ok')
  const excerpts = g.restricted ? [] : files.filter((f) => f.excerpt)
  return (
    <>
      {files.length > 0 && (
        <section aria-labelledby="gz-detail-sums">
          <h3 id="gz-detail-sums" className="t-label mb-2">
            {t('detail.integrity')}
          </h3>
          <dl className="grid grid-cols-[auto_minmax(0,1fr)] items-center gap-x-4 gap-y-1.5 text-[13px]">
            {files.map((f) => (
              <div key={f.lang} className="contents">
                <dt lang={f.lang} className="font-medium text-ink">
                  {NATIVE[f.lang]}
                  <span className="t-num block text-[11.5px] font-normal text-ink3">{size(f)}</span>
                </dt>
                <dd className="min-w-0">
                  <Sha f={f} />
                </dd>
              </div>
            ))}
          </dl>
          <p className="mt-2 text-[12.5px] leading-relaxed text-ink3">{t('detail.integrityNote')}</p>
        </section>
      )}
      {excerpts.length > 0 && (
        <section aria-labelledby="gz-detail-text">
          <h3 id="gz-detail-text" className="t-label mb-2">
            {t('detail.excerpt')}
          </h3>
          <div className="space-y-3">
            {excerpts.map((f) => (
              <blockquote key={f.lang} lang={f.lang} className="rounded-md border border-line bg-bg2/50 px-3 py-2.5 text-[13px] leading-relaxed break-words text-ink2">
                {/* plain text: React escapes it, and it is never set as HTML */}
                {f.excerpt}
                {f.text === 'ocr' && <span className="mt-1 block text-[11.5px] text-ink3">{t('row.ocr')}</span>}
              </blockquote>
            ))}
          </div>
          <p className="mt-2 text-[12.5px] leading-relaxed text-ink3">{t('detail.excerptNote')}</p>
        </section>
      )}
    </>
  )
}

/** The Bill an Act came from and the Act a Bill became: matched by title and date, so each says so and opens the other. */
function Related({ g, onOpen }: { g: GazetteFull; onOpen: (docId: string) => void }) {
  const { t } = useTranslation('gazettes')
  const links = (g.related ?? []).filter((r) => (r.rel === 'bill' || r.rel === 'act') && r.doc_id)
  if (links.length === 0) return null
  return (
    <section aria-labelledby="gz-detail-related">
      <h3 id="gz-detail-related" className="t-label mb-2">
        {t('detail.related')}
      </h3>
      <ul className="space-y-1.5 text-[13.5px]">
        {links.map((r) => (
          <li key={r.doc_id}>
            <span className="text-ink3">{r.rel === 'bill' ? t('detail.relatedBill') : t('detail.relatedAct')}</span>{' '}
            <Button variant="inline" type="button" onClick={() => onOpen(r.doc_id!)} className="link-draw pressable text-left text-ink">
              {r.label || r.doc_id}
            </Button>
          </li>
        ))}
      </ul>
      <p className="mt-2 text-[12.5px] leading-relaxed text-ink3">{t('detail.relatedNote')}</p>
    </section>
  )
}

/** The document opened from a result (`?doc=`): its facts and its files. No text viewer: the PDF opens elsewhere. */
export function GazetteDetail({ docId, known, onClose, onOpen }: { docId: string; known?: Gazette; onClose: () => void; onOpen: (docId: string) => void }) {
  const { t } = useTranslation('gazettes')
  const kindLabel = useKindLabel()
  const typeName = useTypeName()
  const text = useLocalizedText()
  // the gazette stays on screen while the modal fades out
  const id = useLast(docId) ?? ''
  const last = useLast(known)
  const shownKnown = known ?? (last?.doc_id === id ? last : undefined)
  // the full read has the hash and the excerpt; a result the reader opened this from shows at once while it loads
  const q = useGazette(id)
  const full = q.data?.gazette ?? null
  const g: Gazette | GazetteFull | null = full ?? shownKnown ?? null
  const missing = !shownKnown && !q.isPending && !g
  return (
    <DetailModal
      open={!!docId}
      onOpenChange={(o) => !o && onClose()}
      size="lg"
      title={g ? g.untitled ? t('row.untitled', { number: g.number }) : <DocTitle g={g} /> : missing ? t('detail.missing', { id }) : t('detail.loading')}
      description={t('detail.description')}
      bodyClassName="space-y-5 pt-1"
      footer={
        g ? (
          <>
            <a href={GOVERNMENT_PRINTER_URL} target="_blank" rel="noreferrer noopener" className="link-draw inline-flex items-center gap-1 text-ink">
              {t('detail.official')} <ArrowUpRight className="size-3.5" aria-hidden />
            </a>
            {g.cited_by.map((c) => (
              <Link key={c.href} to={c.href} className="link-draw text-ink">
                {t('detail.usedOnGovernment')}
              </Link>
            ))}
            <a href={CORRECTION_URL} target="_blank" rel="noreferrer noopener" className="link-draw inline-flex items-center gap-1 text-ink">
              {t('detail.report')} <ArrowUpRight className="size-3.5" aria-hidden />
            </a>
          </>
        ) : undefined
      }
      footerClassName="justify-start gap-x-5 gap-y-2 text-[13.5px]"
    >
      {!g && q.isPending && <Skeleton className="h-40 w-full" />}
      {g && (
        <>
          <dl className="grid grid-cols-[auto_minmax(0,1fr)] gap-x-5 gap-y-2.5 text-[13.5px]">
            <dt className="text-ink3">{t('detail.type')}</dt>
            <dd>
              <Badge variant="brand">{typeName(g.type)}</Badge>
            </dd>
            {g.number && (
              <>
                <dt className="text-ink3">{t('detail.number')}</dt>
                <dd className="t-num font-mono font-medium text-ink">{g.number}</dd>
              </>
            )}
            <dt className="text-ink3">{t('detail.issued')}</dt>
            <dd className="t-num text-ink">{fmtDate(g.issued_on, 'long')}</dd>
            <dt className="text-ink3">{t('detail.kind')}</dt>
            <dd className="flex flex-wrap items-center gap-2">
              <Badge variant="outline">{kindLabel(g.kind, g.kind_label)}</Badge>
              {g.restricted && <Badge variant="neutral">{t('row.titleOnlyBadge')}</Badge>}
              {g.withdrawn && <Badge variant="warn">{t('row.withdrawn')}</Badge>}
            </dd>
            {g.places.length > 0 && (
              <>
                <dt className="text-ink3">{t('detail.places')}</dt>
                <dd className="text-ink">{g.places.map((p) => text({ en: p.name, si: p.name_si, ta: p.name_ta })).join(', ')}</dd>
              </>
            )}
          </dl>
          {g.restricted && (
            <p className="text-[13px] leading-relaxed text-ink2">
              {t('detail.restricted')} <WhyButton />
            </p>
          )}
          {g.files.some((f) => f.host === 'publisher') && <p className="text-[13px] leading-relaxed text-ink2">{t('privacy.designation')}</p>}
          {full && <Related g={full} onOpen={onOpen} />}
          <section aria-labelledby="gz-detail-files">
            <h3 id="gz-detail-files" className="t-label mb-2">
              {t('detail.files')}
            </h3>
            <FileLinks g={g} stacked />
            <p className="mt-2 text-[12.5px] leading-relaxed text-ink3">{t('detail.filesNote')}</p>
          </section>
          {full && <Facts g={full} />}
          {q.data?.sample && <SampleMark />}
        </>
      )}
    </DetailModal>
  )
}
