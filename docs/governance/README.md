# Governance: personal data in the gazette archive

Version 1.1 · 18 December 2026 · Prepared without legal advice; under review by counsel. These documents are not a legal opinion.

Lanka Data Layer republishes the Government Gazette of Sri Lanka. Many gazettes name private individuals, chiefly in land acquisition and title-settlement notices. From **1 January 2027** Parts I and III of the Personal Data Protection Act, No. 9 of 2022 (PDPA), as amended by Act No. 22 of 2025, come into operation (Order in Gazette Extraordinary No. 2498/16 of 22 July 2026 [3]). The documents in this folder record how the project processes that personal data, on what basis, and with which safeguards.

| Document | What it records | PDPA |
|---|---|---|
| [Legitimate interest assessment](legitimate-interest-assessment.md) | The lawful basis (Schedule I(f)), with the purpose, necessity and balancing tests | s.5, Schedule I(f) and (h)(ii) |
| [Record of processing](record-of-processing.md) | Controller, purposes, data, sources, recipients, processors, transfers, retention, security, requests | s.12 |
| [Data protection impact assessment](dpia.md) | The risks to the people named, the measures and the residual risk, with the owner's sign-off | s.24 (voluntary, see the document) |
| [Privacy request replies](privacy-request-replies.md) | The emails the operator sends from the privacy address: acknowledgement, proof of identity, extension, the completed answers, and refusal | ss.13 to 17, 19 |

The architectural decision is [ADR 0032](../architecture-v2/adr/0032-pdpa-interim-safeguards.md). The governance rule and its reasoned exception are in [08 §6.1](../architecture-v2/08-openness-and-governance.md#61-personal-data-in-the-gazette-archive), and the technical rules in [13 §1.4 and §1.5](../architecture-v2/13-civic-record.md#15-search-and-alerts-migration-0024).

## Why these documents are public

- The git repository is the project's system of record for documents.
- Where individual notice would involve a disproportionate effort, Schedule V item 6(b) asks the controller to make "the relevant information publicly available" [1].
- None of them holds a secret.

## The safeguards, and their state

The assessments rely on these measures. Each document refers to them by number. Where another document still calls one of them in progress, this table is the current state.

| # | Safeguard | State on 31 December 2026 |
|---|---|---|
| M1 | **No search by person.** Gazettes of the title-only kinds (land acquisition, title settlement, designation lists, and the weekly gazette's local, advertising, trade-mark, legal, lands and unknown sections) are found by title, number, date and place only. Their body text is not in the search index, gets no snippet, and is not used by the feeds or the API. A database constraint prevents it from being marked searchable. | In place |
| M2 | **No public text of title-only kinds.** Their extracted text leaves the public monthly text tarballs on GitHub and is kept in a private archive. The checksums of that text are no longer published. | In place since 31 December 2026: 69,045 texts moved, every private copy verified |
| M3 | **Designation and freezing-order lists by title and official link only.** The gazettes of this kind (62 on 31 December 2026) are shown as metadata with a link to the copy on documents.gov.lk. Their PDFs leave the public archive. | In place since 31 December 2026: 177 PDFs moved, every private copy verified |
| M4 | **Search engines.** The API, app and download routes are excluded by `robots.txt` and `X-Robots-Tag: noindex`. The gazette pages of the website carry `noindex, nofollow`. | In place since 31 December 2026 |
| M5 | **A private request channel.** Requests about personal data go to the privacy email address, privacy-lanka-data-layer@prabhavalabs.com, not to public issue forms. The public GitHub forms are kept for corrections only. | In place since 31 December 2026 |
| M6 | **Answers within one month**, extendable by two further months with notice, free of charge, with the reasons for any refusal recorded (s.17 as amended by Act No. 22 of 2025 [2]). | In place since 31 December 2026: stated in the Terms and the privacy notice |
| M7 | **A privacy notice** covering the items of Schedule V, at `/privacy` on the website. | In place since 31 December 2026 |
| M8 | **Person pages for public office holders only**, acting in their official role. | In place |
| M9 | **Withdrawn gazettes are marked** when documents.gov.lk stops listing them. | In place |
| M10 | **Processor terms** with Hetzner and GitHub reviewed, or their adequacy recorded. | Open: owner action |

## Review

- The owner reviews these documents once a year, when counsel advises, and when the processing changes (a new kind of document, a new recipient or processor, or a new place of storage).
- Each review updates the version line at the top of every document it changes.
- Open questions for counsel are listed in each document. Where counsel's advice changes a conclusion, the document is revised, not annotated.

## Sources

The numbers are those of the project's briefing memo to counsel (8 December 2026), which is not published. "Read" means the primary text was read for that memo.

1. Personal Data Protection Act No. 9 of 2022 (read). https://www.parliament.lk/uploads/acts/gbills/english/6242.pdf
2. Personal Data Protection (Amendment) Act No. 22 of 2025, certified 30 October 2025 (read). https://dpa.gov.lk/acts/22-2025_E_251104_201549%20(1).pdf
3. Gazette Extraordinary No. 2498/16 of 22 July 2026, Order under s.1(3) (read). https://www.dpa.gov.lk/Gazet/2498-16_E.pdf
5. Intellectual Property Act No. 36 of 2003, s.8(b) (read). https://www.icta.lk/icta-assets/uploads/2016/03/IntellectualPropertyActNo.36of2003Sectionsr.pdf
6. Right to Information Act No. 12 of 2016, ss.3, 4 and 5(1)(a) (read). https://www.pucsl.gov.lk/wp-content/uploads/2019/01/Right-To-Information-Act-1.pdf
7. Registration of Title Act No. 21 of 1998, ss.12, 13, 14 and 22 (read). https://faolex.fao.org/docs/pdf/srl157199.pdf
8. Land Acquisition Act (Cap. 460), ss.2, 4, 5, 7 and the proviso to s.38. The Act itself was not read; the sections are taken from the Law & Society Trust handbook. https://lst.lk/wp-content/uploads/2025/06/Acquiring-Land-under-the-Land-Acquisition-Act-A-Hand-Book.pdf
9. Constitution of Sri Lanka, Arts. 14(1)(a), 14A, 15(2) and 15(7) (read). https://www.parliament.lk/files/pdf/constitution.pdf
11. Data Protection Authority, Circular No. 01/2026, 7 August 2026 (read). https://dpa.gov.lk/media/DPA_Circular_012026_E.pdf
12. Data Protection Authority, draft directive on instruments for processing outside Sri Lanka (V1.0, 2 October 2024). https://www.dpa.gov.lk/guid/DPA%20-%20Instruments%20for%20Processing%20Data%20Outside%20SL-%20Draft%20Directive%20V%201.0.pdf
15. *P.U. Rangabandara v Mahaweli Authority*, RTIC Appeal 55/2017. http://www.rticommission.lk/web/images/pdf/pu-ranagabandara-masl-50.pdf
19. CJEU C-131/12 *Google Spain* (13 May 2014), for comparison only. https://curia.europa.eu/juris/liste.jsf?num=C-131/12
20. CJEU C-398/15 *Manni* (9 March 2017), for comparison only. https://curia.europa.eu/juris/liste.jsf?num=C-398/15
