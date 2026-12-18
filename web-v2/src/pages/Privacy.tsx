// The privacy notice: one heading per item of PDPA Schedule V. Fully translated; the English text prevails (LegalLanguageNotice).
import { Mail } from 'lucide-react'
import type { ParseKeys } from 'i18next'
import type { ReactElement, ReactNode } from 'react'
import { Trans, useTranslation } from 'react-i18next'
import { Link } from 'react-router'
import { Eyebrow } from '@/components/common/bits'
import { Button } from '@/components/ui/button'
import { Bullets, LegalNav, Part, Sub, num, useHashScroll } from '@/features/legal/layout'
import { LegalLanguageNotice } from '@/features/i18n/LegalLanguageNotice'
import { fmtDate } from '@/lib/format'
import {
  ACKNOWLEDGE_BUSINESS_DAYS,
  CORRECTION_URL,
  DPA_URL,
  EXTENSION_MONTHS,
  GOVERNANCE_URL,
  GOVERNMENT_PRINTER_URL,
  LEGAL_UPDATED,
  LOG_RETENTION_DAYS,
  OPERATOR,
  PRIVACY_EMAIL,
  PRIVACY_MAILTO,
  REPLY_MONTHS,
} from '@/lib/legal'

const SECTIONS = ['controller', 'purposes', 'interest', 'data', 'source', 'recipients', 'transfers', 'retention', 'safeguards', 'rights', 'visitors', 'changes'] as const
type Section = (typeof SECTIONS)[number]

const ext = 'link-draw text-ink'
const out = (href: string) => <a href={href} target="_blank" rel="noreferrer noopener" className={ext} />
const mail = <a href={PRIVACY_MAILTO} className={`${ext} [overflow-wrap:anywhere]`} />
const strong = <strong />

// local-storage key, then its description key under visitors.store
const STORED: [string, 'theme' | 'lang' | 'langHint' | 'workspace' | 'draft' | 'maps' | 'govHint' | 'seen' | 'engine'][] = [
  ['ldl-theme', 'theme'],
  ['ldl.lang', 'lang'],
  ['ldl.langHint', 'langHint'],
  ['ldl-ws-ui/1', 'workspace'],
  ['ldl:draft', 'draft'],
  ['ldl-maps/1', 'maps'],
  ['ldl-gov-hint', 'govHint'],
  ['ldl.gazettes.seen', 'seen'],
  ['ldl.analysis.engine_revision', 'engine'],
]

function StoredTable() {
  const { t } = useTranslation('privacy')
  return (
    <div className="overflow-hidden rounded-xl border border-line bg-bg2">
      {STORED.map(([k, v]) => (
        <div key={k} className="grid grid-cols-1 gap-x-5 gap-y-1 border-b border-line px-4 py-3 text-[14px] last:border-0 sm:grid-cols-[250px_1fr]">
          <code className="font-mono text-[12px] [overflow-wrap:anywhere] text-ink">{k}</code>
          {/* i18n-used: privacy:visitors.store. */}
          <span>{t(`visitors.store.${v}`)}</span>
        </div>
      ))}
    </div>
  )
}

/** The private channel, shown in the rights section: the address as text (a mailto link is not always handled) and a button. */
function RequestCard() {
  const { t } = useTranslation('privacy')
  return (
    <div className="surface p-5">
      <div className="t-label">{t('rights.howTitle')}</div>
      <p className="mt-2 text-[14px] leading-relaxed text-ink2">
        <Trans t={t} i18nKey="rights.how" values={{ email: PRIVACY_EMAIL }} components={[mail]} />
      </p>
      <div className="mt-4 flex flex-wrap gap-2.5">
        <Button asChild>
          <a href={PRIVACY_MAILTO}>
            <Mail /> {t('rights.button')}
          </a>
        </Button>
        <Button variant="outline" asChild>
          <a href={CORRECTION_URL} target="_blank" rel="noreferrer noopener">
            {t('rights.correction')}
          </a>
        </Button>
      </div>
      <p role="note" className="mt-4 rounded-lg border border-[color-mix(in_oklab,var(--warn)_35%,var(--line))] bg-warn-soft px-3.5 py-3 text-[13.5px] leading-relaxed text-ink">
        {t('rights.notForms')}
      </p>
    </div>
  )
}

/** A string of the privacy namespace with markup: `<0>` is bold unless other components are given. */
function T({ k, values, components = [strong] }: { k: ParseKeys<'privacy'>; values?: Record<string, unknown>; components?: ReactElement[] }) {
  const { t } = useTranslation('privacy')
  return <Trans t={t} i18nKey={k} values={values} components={components} />
}

function Body({ id }: { id: Section }) {
  const { t } = useTranslation('privacy')
  switch (id) {
    case 'controller':
      return (
        <>
          <p>{t('controller.p1', { operator: OPERATOR })}</p>
          <p>
            <T k="controller.p2" values={{ email: PRIVACY_EMAIL }} components={[mail]} />
          </p>
          <p>{t('controller.p3')}</p>
          <p>{t('controller.law')}</p>
        </>
      )
    case 'purposes':
      return (
        <>
          <p>{t('purposes.intro')}</p>
          <Bullets items={[t('purposes.transparency'), t('purposes.record'), t('purposes.accountability')]} />
          <p>
            <T k="purposes.basis" />
          </p>
          <p>{t('purposes.archiving')}</p>
          <p>{t('purposes.special')}</p>
          <p>{t('purposes.requests')}</p>
        </>
      )
    case 'interest':
      return (
        <>
          <p>{t('interest.p1')}</p>
          <p>{t('interest.p2')}</p>
        </>
      )
    case 'data':
      return (
        <>
          <p>{t('data.intro')}</p>
          <Bullets items={[t('data.land'), t('data.designation'), t('data.office'), t('data.weekly')]} />
          <p>{t('data.children')}</p>
          <p>{t('data.held')}</p>
        </>
      )
    case 'source':
      return (
        <>
          <p>
            <T k="source.p1" components={[out(GOVERNMENT_PRINTER_URL)]} />
          </p>
          <p>{t('source.p2')}</p>
        </>
      )
    case 'recipients':
      return (
        <>
          <p>{t('recipients.public')}</p>
          <p>{t('recipients.processors')}</p>
          <Bullets items={[t('recipients.hetzner'), t('recipients.github'), t('recipients.cloudflare')]} />
          <p>{t('recipients.openfreemap')}</p>
          <p>{t('recipients.noSale')}</p>
        </>
      )
    case 'transfers':
      return (
        <>
          <p>{t('transfers.p1')}</p>
          <p>{t('transfers.p2')}</p>
          <Bullets items={[t('transfers.comply'), t('transfers.minimise'), t('transfers.processors')]} />
        </>
      )
    case 'retention':
      return (
        <>
          <p>{t('retention.archive')}</p>
          <p>{t('retention.withdrawn')}</p>
          <p>{t('retention.requests')}</p>
          <p>{t('retention.review')}</p>
        </>
      )
    case 'safeguards':
      return (
        <>
          <p>
            <T k="safeguards.intro" components={[out(GOVERNANCE_URL)]} />
          </p>
          <Bullets
            items={(['noSearch', 'noText', 'designation', 'noindex', 'people', 'withdrawn', 'security'] as const).map((k) => (
              <T key={k} k={`safeguards.${k}`} />
            ))}
          />
          <p>{t('safeguards.limit')}</p>
        </>
      )
    case 'rights':
      return (
        <>
          <p>{t('rights.intro')}</p>
          <Bullets items={(['access', 'rectification', 'erasure', 'objection'] as const).map((k) => <T key={k} k={`rights.${k}`} />)} />
          <RequestCard />
          <p>{t('rights.identity')}</p>
          <Sub>{t('rights.whenTitle')}</Sub>
          <p>{t('rights.when', { ack: ACKNOWLEDGE_BUSINESS_DAYS })}</p>
          <p>{t('rights.refusal')}</p>
          <p>
            <T k="rights.complaint" components={[out(DPA_URL)]} />
          </p>
          <p>{t('rights.gdpr')}</p>
        </>
      )
    case 'visitors':
      return (
        <>
          <p>{t('visitors.p1')}</p>
          <Sub>{t('visitors.storedTitle')}</Sub>
          <p>{t('visitors.stored')}</p>
          <StoredTable />
          <Sub>{t('visitors.sharedTitle')}</Sub>
          <p>{t('visitors.shared')}</p>
          <Sub>{t('visitors.servicesTitle')}</Sub>
          <Bullets items={[<T key="o" k="visitors.openfreemap" />, <T key="l" k="visitors.links" />]} />
          <Sub>{t('visitors.logsTitle')}</Sub>
          <p>
            {t('visitors.logs')} {LOG_RETENTION_DAYS === null ? t('visitors.logsGeneral') : t('visitors.logsDays', { days: LOG_RETENTION_DAYS })}
          </p>
        </>
      )
    case 'changes':
      return <p>{t('changes.p1')}</p>
  }
}

export default function Privacy() {
  const { t } = useTranslation('privacy')
  useHashScroll()
  const updated = fmtDate(LEGAL_UPDATED)

  return (
    <div className="mx-auto max-w-[1240px] px-5 pt-28 pb-10 sm:px-8 sm:pt-32">
      <header className="grid grid-cols-1 gap-10 pb-12 lg:grid-cols-[1.15fr_1fr] lg:items-stretch">
        <div>
          <Eyebrow>{t('header.eyebrow')}</Eyebrow>
          <h1 className="t-h1 mt-5">{t('header.title')}</h1>
          <LegalLanguageNotice className="mt-6 max-w-[56ch]" />
          <p className="t-lead mt-5 max-w-[56ch]">{t('header.lead')}</p>
        </div>
        <dl className="grid grid-cols-2 gap-px overflow-hidden rounded-2xl border border-line bg-line lg:h-full lg:grid-rows-2">
          {(
            [
              [t('header.controller'), OPERATOR],
              [t('header.email'), <a key="m" href={PRIVACY_MAILTO} className={`${ext} [overflow-wrap:anywhere]`}>{PRIVACY_EMAIL}</a>],
              [t('header.reply'), t('header.replyValue', { months: REPLY_MONTHS, extra: EXTENSION_MONTHS })],
              [t('header.updated'), updated],
            ] as [string, ReactNode][]
          ).map(([k, v]) => (
            <div key={k} className="flex min-w-0 flex-col justify-between gap-4 bg-bg2 p-5">
              <dt className="text-[12.5px] text-ink3">{k}</dt>
              <dd className="text-[15px] leading-snug font-medium text-ink">{v}</dd>
            </div>
          ))}
        </dl>
      </header>

      <div className="grid grid-cols-1 gap-x-14 border-t border-line lg:grid-cols-[230px_minmax(0,1fr)]">
        <LegalNav
          label={t('nav.label')}
          // i18n-used: privacy:sections.
          items={SECTIONS.map((id) => ({ id, title: t(`sections.${id}`) }))}
          footer={
            <>
              {t('nav.updated', { date: updated })}
              <br />
              <Trans t={t} i18nKey="nav.terms" components={[<Link key="t" to="/terms" className="link-draw text-ink2" />]} />
            </>
          }
        />
        <div className="min-w-0 lg:border-l lg:border-line lg:pl-14">
          {SECTIONS.map((id, i) => (
            <Part key={id} id={id} n={num(i)} title={t(`sections.${id}`)}>
              <Body id={id} />
            </Part>
          ))}
        </div>
      </div>
    </div>
  )
}
