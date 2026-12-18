# Record of processing activities

Version 1.1 · 18 December 2026 · Prepared without legal advice; under review by counsel. This is not a legal opinion.

This record is part of the Data Protection Management Programme required by s.12 of the PDPA [1], which covers records of processing, a complaints mechanism and facilitation of the rights in ss.13 to 16 and 18. Numbers in square brackets refer to the sources in the [governance README](README.md#sources); M1 to M10 are the safeguards listed there.

## 1. Controller

| Item | Entry |
|---|---|
| Operator | Prabhava Labs, Sri Lanka |
| Controller | **Open question.** Whether the controller is Prabhava Labs or its owner as an individual, and whether that matters, is question 1 to counsel. Until counsel answers, Prabhava Labs acts as controller. |
| Contact | The privacy email address, privacy-lanka-data-layer@prabhavalabs.com |
| Data protection officer | None appointed. Under s.20(1), as amended, a DPO is mandatory for a Ministry or Department, or where the core activities consist of systematic monitoring, of special categories of data at a scale to be prescribed, or of categories of processing that the Authority determines by guidelines (s.20(1)(b)(iii)). The project is not a Ministry or Department and monitors no one; whether its special-category gazettes could fall within a prescribed scale or future guidelines is open, and no such guidelines have been issued. The role may be outsourced (s.56). To be reviewed with counsel (memo question 13). |

## 2. Processing activities

### A. The gazette archive

| Item | Entry |
|---|---|
| Purposes | Transparency of state action, in particular on land; a durable historical record of the Gazette; accountability of public bodies. Archiving and historical research are purposes within s.6(2). |
| Lawful basis | Schedule I(f), legitimate interests. See the [legitimate interest assessment](legitimate-interest-assessment.md). No Schedule II condition is relied on; designation lists are to be restricted (M3, in progress; due before 1 January 2027). |
| Data subjects | Claimants, owners and other persons interested in land named in land acquisition and title-settlement notices; individuals named in designation and proscription lists and freezing orders; public officers appointed or removed; persons named in weekly-gazette court, probate, insolvency, change-of-name and examination notices. |
| Categories of data | Names; parcel, lot and village details; official roles; for designation lists, data that may relate to offences (a special category under s.56). Children may be named incidentally in land notices. |
| Volume (4 December 2026) | 39,576 gazettes in all; about 25,000 land acquisition and title-settlement notices (about 9,400 and 15,600); 59 designation lists (dated 2011-08-29 to 2026-11-25), with 168 PDFs. |
| Source | The Government Gazette as listed on documents.gov.lk: a publicly accessible official source (Schedule V item 4). The data is not obtained from the data subjects. |
| Operations | Collection (scheduled harvest), storage and preservation (PDFs, extracted text, metadata), extraction of text (OCR where needed), classification by kind, matching of places named in titles, indexing for search (title, number, date and place only for title-only kinds, M1), and making available on the website, the API, the feeds and the public archive. |
| Recipients | The general public (website, API, feeds, public GitHub archive). The processors in §3. |
| Retention | See §5. |

### B. Requests about personal data

| Item | Entry |
|---|---|
| Purpose | Answering requests for access, rectification, erasure and objection, and complaints. |
| Lawful basis | Schedule I(f) (handling the request), and the s.12 duty to facilitate rights. |
| Data | The requester's name, contact details, the record concerned, and the correspondence. |
| Channel | The privacy email address, privacy-lanka-data-layer@prabhavalabs.com. The operator's replies follow the [privacy request replies](privacy-request-replies.md). Requests are to be private and not posted in public issue forms (M5, in progress; due before 1 January 2027). |
| Recipients | The operator only. The public transparency log records the date, requester category and outcome, with no personal details. |
| Retention | Not yet decided. Open owner action. |

### C. Visitors to the website

| Item | Entry |
|---|---|
| Purpose | Running the service, enforcing rate limits and investigating abuse. |
| Data | Standard request details recorded by the server and the proxy in front of it: IP address, requested address, time, browser type. The browser also contacts OpenFreeMap directly for the basemap. |
| Retention | Logs are rotated automatically; a number of days is not yet stated (open owner action, as in the privacy notice). |

## 3. Processors and other services

| Service | Role | Location | Data | State of terms (s.21(1)(b)) |
|---|---|---|---|---|
| Hetzner | Hosting of the server (database, search index, extracted text) | Germany | All of activity A, and the server logs of C | Not yet reviewed. Owner action. |
| GitHub | Hosting of the public archive (PDFs, metadata, public text) and, once M2 is deployed, the private archive | United States | Activity A | Not yet reviewed. GitHub's standard terms for a free organisation may not satisfy s.21; whether GitHub is a processor or an independent controller is memo question 9. Owner action. |
| Cloudflare | Proxy in front of the website | Global network | Request details of C | Not yet reviewed. Owner action. |
| OpenFreeMap | Basemap, requested by the visitor's browser | — | Request details of C | Not a processor of the project's data; disclosed to visitors. |

## 4. Cross-border data flows

- **Storage in Germany (Hetzner) and the United States (GitHub).** The data leaves Sri Lanka for processing in a third country, which appears to fall within the definition of a cross-border data flow in s.56 as amended [2] (memo question 8; to be confirmed by counsel).
- **Publication worldwide.** Whether making files available on the open web is itself a cross-border data flow is unclear (memo question 8).
- **The rule.** New s.26(1) allows a flow "only where such controller … ensures compliance with the provisions of Part I, Part II and sections 20, 21, 22, 23, 24 and 25", and s.26(2) requires the controller to adopt the instruments specified by directive of the Authority under s.33(c) [2]. That directive has not been issued under the new s.26. The draft directive of 2 October 2024 [12] was made under the old s.26, and Circular No. 01/2026 [11] still points to it.
- **What the project does meanwhile.** It complies with Part I and the duties of Part III, is putting processor terms in place or recording their adequacy (M10, open), and tracks the Authority's directive.

## 5. Retention

- **The archive is kept indefinitely.** Its value is historical: the Gazette is the record of the state's acts, and the official source can withdraw items. The proviso to s.9 allows data processed for archiving and historical research to be stored for longer, subject to the security duty in s.10 [1].
- **Withdrawn gazettes** are marked when documents.gov.lk stops listing them, not deleted (M9).
- **Restriction instead of deletion.** Where a request is upheld, the project may restrict presentation (title and link only, or suspension) rather than alter an official text.
- **Review.** The retention statement and the safeguards are reviewed once a year and whenever counsel advises.

## 6. Security measures (s.10)

- The server is a single host with the database, the search index and the extracted text; the public website and API are behind a proxy, with rate limits.
- Every archived PDF and text tarball is verified by SHA-256 checksum against GitHub's digest and size; a tampered file is refused on read.
- With M2 (in progress), the engine will check that the private archive is private before uploading anything to it; if it is not, title-only text stays on the server and is not uploaded anywhere.
- A database constraint prevents the body text of a title-only kind from being made searchable (M1).
- Search engines are kept off the API routes; the same for the gazette pages is in progress (M4).
- Breach notification follows the rules to be made under s.23; none has been made yet.

## 7. Requests and their deadlines

Part II (rights) is not yet in force, but s.12(1)(h) requires the management programme to facilitate the rights in ss.13 to 16 and 18 [1]. The project therefore handles requests now as if Part II applied.

- **Channel:** the privacy email address, privacy-lanka-data-layer@prabhavalabs.com (M5); replies follow the [privacy request replies](privacy-request-replies.md).
- **Deadline:** within one month of receipt, extendable by two further months with notice to the requester; free of charge (s.17(1), (1A) to (1C) and (6), as amended by Act No. 22 of 2025 [2]). This replaces the former "twenty-one working days" (M6); the updated Terms and the privacy notice say so (in review).
- **Refusals:** the reasons are recorded (s.17(3)). Grounds for refusal under s.17(2) include "the rights and freedoms of other persons under any written law" [1].
- **Erasure:** under s.16, only where processing contravenes ss.5 to 11, consent is withdrawn, or written law or a court requires it [1].
- **Objection:** under s.14(2), available against processing on Schedule I(e) or (f) [1]. Because the project relies on Schedule I(f), objections are assessed case by case against the legitimate interest assessment.
- **Appeal and complaint:** to the Data Protection Authority (s.19), then to the Court of Appeal [1].

## 8. Open questions and owner actions

- Controller identity (counsel, question 1).
- DPO (counsel, question 13).
- Processor terms with Hetzner, GitHub and Cloudflare (owner, M10).
- Retention periods for request correspondence and for server logs (owner).
- The privacy email address: chosen (owner, 18 December 2026); the mailbox must exist before the privacy notice is deployed (M5).
