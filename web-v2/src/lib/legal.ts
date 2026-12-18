// The facts the legal pages and the Credits page share, in one place.

/** Operator of the site and the service. */
export const OPERATOR = 'Prabhava Labs'

const FORMS = 'https://github.com/lanka-data-layer/archive-gazettes/issues/new'
/** Where to start: the issue-form chooser. The forms are public GitHub issues, for corrections of fact and licence or credit questions: never for personal data. */
export const CONTACT_URL = `${FORMS}/choose`
/** Report a mistake in a record or an extraction. */
export const CORRECTION_URL = `${FORMS}?template=1-correction.yml`
/** A publisher or rights holder corrects a credit or a licence, or asks us to remove their dataset. Not for personal data. */
export const LICENCE_REQUEST_URL = `${FORMS}?template=2-licence-or-credit.yml`
/**
 * The private channel for every request about personal data (access, rectification, erasure, objection, complaints).
 * The single source of the address: everything else imports it, and scripts/check-legal.mjs fails on any other address in src/.
 */
// The mailbox must exist before this is deployed.
export const PRIVACY_EMAIL = 'privacy-lanka-data-layer@prabhavalabs.com'
export const PRIVACY_MAILTO = `mailto:${PRIVACY_EMAIL}`

/** Date of the latest revision of the Terms, Privacy and Licensing text (shown as "Updated"), as an ISO day: format it with fmtDate. */
export const LEGAL_UPDATED = '2026-12-18'

/** The public gazette archive: one release asset per PDF, each verified by SHA-256. A reference copy, never the official version. */
export const ARCHIVE_URL = 'https://github.com/lanka-data-layer/archive-gazettes'
/** The official publisher of the gazettes. */
export const GOVERNMENT_PRINTER_URL = 'https://documents.gov.lk'
/** Source code of the platform. */
export const REPO_URL = 'https://github.com/prabhavalabs/lanka-data-layer'
/** The governance documents: legitimate interest assessment, record of processing and impact assessment. */
export const GOVERNANCE_URL = `${REPO_URL}/tree/main/docs/governance`
/** The Data Protection Authority of Sri Lanka, where a requester can complain (PDPA s. 19). */
export const DPA_URL = 'https://www.dpa.gov.lk'

/**
 * PDPA s. 17 as amended by Act No. 22 of 2025: a request is answered within one month of receipt, free of charge, and the
 * deadline can be extended by two further months with notice and reasons. The legal text spells these out in words
 * ("one month", "two further months"), so scripts/check-legal.mjs fails if either number changes without the text.
 */
export const REPLY_MONTHS = 1
export const EXTENSION_MONTHS = 2
/** First reply to any request, in business days. */
export const ACKNOWLEDGE_BUSINESS_DAYS = 2

/**
 * How long server logs are kept. null = not stated in the infrastructure config, so the page describes it generally.
 * TODO(owner): the compose files only cap the container log size (5 files of 20 MB); nginx's access-log retention and Cloudflare's
 * own logs are not configured in the repository. Set a number of days here once it is decided and the page will state it.
 */
export const LOG_RETENTION_DAYS: number | null = null
