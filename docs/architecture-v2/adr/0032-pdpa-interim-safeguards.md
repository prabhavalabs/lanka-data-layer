# ADR 0032: The gazette archive under the PDPA: legitimate interests, a recorded exception, and interim safeguards

Status: proposed · 2026-12-08 · Amends: [08 §6](../08-openness-and-governance.md#61-personal-data-in-the-gazette-archive), [13 §1.4 and §1.5](../13-civic-record.md#15-search-and-alerts-migration-0024) · Affects: [ADR 0028](0028-github-sole-home-of-public-pdfs.md), [ADR 0029](0029-github-text-and-source-files.md) · Assessments: [docs/governance](../../governance/README.md)

Prepared without legal advice; under review by counsel. This is not a legal opinion.

## Context

- From **1 January 2027**, Parts I and III of the Personal Data Protection Act, No. 9 of 2022, as amended by Act No. 22 of 2025, come into operation (Order in Gazette Extraordinary No. 2498/16 of 22 July 2026). Harvesting, storing, extracting, indexing and making gazettes available are all "processing" (s.56), the controller is in Sri Lanka (s.2), and the Act has no exclusion for data already published.
- The archive held 39,576 gazettes on 4 December 2026. About 25,000 of them (about 9,400 land acquisition and about 15,600 title-settlement notices) name claimants and owners with parcel and village details. 59 designation lists, consolidated lists and freezing orders name individuals and may be special-category data relating to offences.
- 08 §6 says that sources containing named private individuals "are rejected at registration". The gazette archive is an exception to that rule, and it was not recorded.
- The site already offers no search by person (13 §1.5). But the monthly text tarballs on GitHub (ADR 0029) hold the full text of land notices, so anyone can download them and search for a name. This undermines the promise the balancing test relies on.
- Privacy requests go through public GitHub issue forms, and the Terms cite a 21-working-day deadline that Act No. 22 of 2025 replaced with one month (+2 with notice), free of charge (s.17).
- There was no written lawful basis, record of processing, legitimate interest assessment or retention statement.

## Options considered

1. **Keep everything public as it is.** Simplest, full research value. Weakest balancing case because of the bulk text and the designation lists, and the Terms are partly out of date. Rejected.
2. **Keep the archive public, with safeguards** (chosen): remove the text of title-only kinds from the public tarballs; reduce designation lists to metadata and the official link; publish a privacy notice, the assessments and a retention statement; a private request channel; the s.17 deadlines; `noindex` on the pages that render these gazettes; processor terms.
3. **Move the land notices to a private repository.** About 60% of the archive re-uploaded; the site loses direct PDF links; the historical record is lost if documents.gov.lk removes items; storage is still processing, so most Part I and III duties remain. Rejected for now as disproportionate; it stays available if counsel advises.

## Decision

1. **Lawful basis: Schedule I(f), legitimate interests.** Schedule I(e) is not relied on, because Schedule I(g) defines public interest in terms of official authorities and the project has no statutory mandate. Archiving and research are purposes under s.6(2) and the proviso to s.9, not the basis. No Schedule II condition is claimed for the designation lists.
2. **The exception is recorded** in 08 §6.1: the gazette archive may hold official texts that name private individuals, because they are statutory public notices (Land Acquisition Act ss.4 and 7; Registration of Title Act ss.12 and 14), and only with the safeguards below.
3. **Safeguards, in place before 1 January 2027:**
   - search by title, number, date and place only for the title-only kinds (13 §1.5, unchanged);
   - **no public text of title-only kinds**: their text moves to the private archive `lanka-data-layer/archive-private` (release `text-YYYY-MM`, same asset names as the public ones), and the public tarballs, manifests and metadata lines no longer carry it or its checksum (68,470 text files over 190 months on 4 December 2026);
   - **designation lists by title and official link only**: a new policy list `RESTRICTED_KINDS = ["designation_lists"]`, a subset of the title-only kinds. Their PDFs (168 files over 126 releases) move to private releases `gazettes-restricted-YYYY`; the API shows `host: "publisher"` with the documents.gov.lk URL and redirects the PDF route there;
   - `noindex, nofollow` on the `/gazettes` pages (nginx `X-Robots-Tag` and a robots meta tag); `robots.txt` stays open for them so crawlers can see the noindex;
   - private requests by email to the privacy email address (to be published); the public GitHub forms for corrections only;
   - answers within one month, extendable by two months with notice, free, with reasons for a refusal recorded (s.17(3));
   - a privacy notice at `/privacy` covering Schedule V;
   - person pages for public office holders only (unchanged).
4. **Retention.** The archive is kept indefinitely: its value is historical and the source can withdraw items. Withdrawn gazettes are marked. The safeguards are reviewed yearly and whenever counsel advises.
5. **Assessments are public,** in `docs/governance/`: a legitimate interest assessment, a record of processing (s.12) and a short DPIA.

## Consequences

- **Storage split.** Text has two scopes per month (public and private); migration 0030 gives `docs.text_archives` a `scope` and a composite key. The sweep evicts a title-only text only once it is verified in a private tarball. Without a private repository the text is held locally, never leaked. Replacing the public back catalogue is a separate owner step (stage, then promote). Restricted PDFs are recorded in the existing `docs.files.mirror_*` columns, so the PDF prune guard is unchanged.
- **API contract change** for restricted kinds only: `files[].host` gains the value `publisher`, `files[].url` is the documents.gov.lk URL, and `GET /v2/documents/{doc_id}/{lang}.pdf` answers 302 to the publisher (or 404 when there is no publisher URL). The owner approved this change on 8 December 2026.
- **Public git history keeps old lines** (text checksums, designation links). The owner decided on 8 December 2026 not to rewrite it: the old commits hold only hashes and links, not the text itself, and a rewrite would need a force push.
- **The bulk PDFs of land and title notices stay public.** That is the residual risk the assessments accept.
- **Deadline.** Every safeguard must be deployed by 31 December 2026. If one is not, the DPIA's residual risk is high and the assessments must be revisited.
- **Open for counsel:** the controller's identity, the archiving purpose of a private archive, the status of designation lists, cross-border flows and GitHub's role, and the DPO. These are listed in the governance documents.
