// The facts the legal pages and the Credits page share, in one place.

/** Operator of the site and the service. */
export const OPERATOR = 'Prabhava Labs'

const FORMS = 'https://github.com/lanka-data-layer/archive-gazettes/issues/new'
/** Where to start: the issue-form chooser. Requests are public GitHub issues. */
export const CONTACT_URL = `${FORMS}/choose`
/** Report a mistake in a record or an extraction. */
export const CORRECTION_URL = `${FORMS}?template=1-correction.yml`
/** Privacy, erasure, objection or takedown request; has a "contact me for a private channel" checkbox. */
export const PRIVACY_REQUEST_URL = `${FORMS}?template=2-privacy-or-takedown.yml`
/**
 * Optional email for requests. Null for now: requests go through the public issue forms above.
 * TODO(owner): set an address here when there is one; the legal pages then show it automatically.
 */
export const CONTACT_EMAIL: string | null = null

/** Date of the latest revision of the Terms, Privacy and Licensing text (shown as "Updated"), as an ISO day: format it with fmtDate. */
export const LEGAL_UPDATED = '2026-12-04'

/** The public gazette archive: one release asset per PDF, each verified by SHA-256. A reference copy, never the official version. */
export const ARCHIVE_URL = 'https://github.com/lanka-data-layer/archive-gazettes'
/** The official publisher of the gazettes. */
export const GOVERNMENT_PRINTER_URL = 'https://documents.gov.lk'
/** Source code of the platform. */
export const REPO_URL = 'https://github.com/prabhavalabs/lanka-data-layer'

/** Days the Personal Data Protection Act No. 9 of 2022 (s. 17) allows for a reply; we use it for every request. */
export const REPLY_WORKING_DAYS = 21
/** First reply to a takedown or correction request, in business days. */
export const ACKNOWLEDGE_BUSINESS_DAYS = 2

/**
 * How long server logs are kept. null = not stated in the infrastructure config, so the page describes it generally.
 * TODO(owner): the compose files only cap the container log size (5 files of 20 MB); nginx's access-log retention and Cloudflare's
 * own logs are not configured in the repository. Set a number of days here once it is decided and the page will state it.
 */
export const LOG_RETENTION_DAYS: number | null = null
