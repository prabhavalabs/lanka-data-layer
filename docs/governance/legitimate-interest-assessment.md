# Legitimate interest assessment: the gazette archive

Version 1 · 8 December 2026 · Prepared without legal advice; under review by counsel. This is not a legal opinion.

Numbers in square brackets refer to the sources in the [governance README](README.md#sources). M1 to M10 are the safeguards listed there.

## 1. The processing assessed

Lanka Data Layer harvests every Gazette Extraordinary listed on documents.gov.lk, in Sinhala, Tamil and English where they exist, and is adding the weekly gazettes, Acts and Bills. For each gazette it stores the PDFs, the text extracted from them (by OCR where needed) and metadata: number, date, title, issuing body, the places named in the title, and a kind. It republishes the PDFs and the metadata, and offers search by title, number, date and place.

On 4 December 2026 the archive held 39,576 gazettes. The personal data in them is chiefly:

- about 9,400 land acquisition notices under the Land Acquisition Act, and about 15,600 title-settlement ("Bim Saviya") notices under the Registration of Title Act No. 21 of 1998. Together, about 25,000 gazettes name claimants and owners and give parcel, lot and village details;
- 59 designation and proscription lists, consolidated lists and freezing orders that name individuals;
- appointments and removals of public officers;
- in the weekly gazette, court, probate, insolvency, change-of-name and examination notices.

All of this is "processing" of "personal data" under s.56 of the PDPA [1]: the definition of processing includes collection, storage, preservation, retrieval, disclosure, making available and combination. The Act has no exclusion for data that has already been published.

## 2. The basis chosen, and why

The basis is **Schedule I(f): legitimate interests**, "except where such interests are overridden by the interests of the data subject" [1].

- **Schedule I(e)** (a task carried out in the public interest, or under powers conferred by written law) was considered and not chosen. "Public interest" in Schedule I(g) is defined in terms of health and processing "by official authorities for achieving the purposes or objects laid down by law". The project is not an official authority and has no statutory mandate.
- **Archiving and research are purposes, not the basis.** Section 6(2) provides that further processing for "archiving purposes in the public interest, scientific research, historical research or statistical purposes" is not incompatible with the original purpose, and the proviso to s.9 allows such data to be stored for longer [1]. Both are subject to the security duty in s.10. They support the purpose and retention of the archive; they do not by themselves make the processing lawful.
- **Special categories.** The 59 designation lists may be data "relating to offences, criminal proceedings and convictions" (s.56 and Schedule II). The project has found no clear Schedule II condition for them: condition (d) does not apply, because the State published the data, not the data subject; conditions (f) and (h) require written law or the Schedule I(g) public interest. They are therefore being reduced to metadata and an official link (M3, in progress; due before 1 January 2027) until counsel advises. This assessment covers ordinary personal data; it does not claim a basis for those lists.

## 3. Purpose test: is there a legitimate interest?

The interests pursued are these.

1. **Transparency of state action on land.** Land acquisition and title settlement are exercises of state power over private land. The notices exist so that affected people can object and claim within set periods: a s.4 notice under the Land Acquisition Act opens a period for objections, and a s.7 notice calls on "persons interested" to state their claims [8]; under the Registration of Title Act the Commissioner calls for claimants by Gazette notice (s.12) and publishes the determination naming the claimants found eligible (s.14), with an appeal to the District Court (s.22) [7]. A complete, searchable record of these notices lets the public, researchers and journalists see where and how often the state acquires land.
2. **A durable historical record.** documents.gov.lk is the official source, but it can stop listing items. An independent, verified archive keeps the record available.
3. **Accountability of public bodies,** through appointments, regulations and orders that can be found and cited.

These interests are lawful and are supported by the wider legal context:

- official texts of a legislative, administrative or legal nature have no copyright (Intellectual Property Act s.8(b)) [5]. This settles copyright only, not personal data;
- the Constitution protects freedom of speech and expression including publication (Art. 14(1)(a)) and access to information as provided by law (Art. 14A) [9];
- the Right to Information Commission has held that a privacy refusal "manifestly does not apply to vesting orders or gazette notifications, which are public documents", and ordered land-acquisition notices to be released (*Rangabandara*) [15].

These points support the interest. They are not a defence on their own: the PDPA has no journalistic or archival exemption, and s.40, which recognises exemptions "provided for in any law", is in Part VII and not yet in force [1].

**Conclusion of the purpose test:** a legitimate interest exists.

## 4. Necessity test: is the processing necessary for that interest?

| Element | Necessary? | Reasoning |
|---|---|---|
| Storing the PDFs | Yes | The archive's value is the official text itself, verified by checksum. A summary would not serve the historical or transparency purpose. |
| Public PDFs of land and title notices | Yes, for now | They are the record the interest is about. Keeping them public is weighed in §5 (residual risk R1). |
| Public PDFs of designation lists | **No** | The official copy is on documents.gov.lk; a link serves the purpose (M3). |
| Searchable body text of title-only kinds | **No** | Searching by title, number, date and place finds every notice about a place or project. Searching the body would add search by person, which the purposes do not need (M1). |
| Public bulk text of title-only kinds | **No** | Bulk text adds nothing the PDFs do not give a reader, and it makes name search over the whole archive trivial (M2). |
| Extracted text, privately held | Yes | It is needed for classification, place matching and the excerpts of searchable kinds. Under M2 (in progress; due before 1 January 2027) it is kept in a private archive, not published. |
| Person pages | Only for public office holders | The accountability purpose concerns office holders in their official role (M8). |

**Conclusion of the necessity test:** the processing is necessary once the elements marked "No" are removed. The safeguards M1 to M3 remove them.

## 5. Balancing test: do the interests of the people named override?

**Factors for the processing.**

- **Reasonable expectations.** Schedule I(h)(ii) asks "whether a data subject reasonably expects at the time and in the context of the collection … that processing for that purpose may take place" [1]. The people named in land and title notices are named because the law requires public notice in the Gazette, precisely so that it reaches the public [7][8]. Under the Land Acquisition Act the notices before acquisition are also exhibited on or near the land, in three languages [8].
- **Source.** The data comes from a publicly accessible official source, unaltered.
- **Nature of the data.** Names, parcel, lot and village details in a property notice. This is not special-category data.
- **Findability.** Since M1, the archive cannot be searched by a person's name. The EU comparison in *Google Spain* [19] treats findability separately from publication, which supports a design that publishes the record but does not offer name search.

**Factors against.**

- **Time.** The objection, claim and appeal periods close. Availability that is perpetual, worldwide and in bulk goes beyond what the notice was for, and the expectation in Schedule I(h)(ii) may weaken over time (memo question 3 to counsel). *Manni* [20], for comparison only, found no general right to erasure from official registers but allowed case-by-case restriction after a "sufficiently long period".
- **Bulk text.** Until M2 is complete, the full text of land notices is downloadable from GitHub and can be searched for a name. This undermines M1 in practice and is the most serious factor against the processing.
- **Minors.** Children may be named incidentally as heirs or claimants in land notices.
- **Re-identification and misuse.** Parcel and village details could help someone locate a person or attempt land fraud.

**Mitigations.** M1 to M9 together: no name search; no public text of title-only kinds; designation lists by title and official link only; `noindex` on the pages that render these gazettes; a private request channel with answers within one month (+2 with notice), free, with the reasons for any refusal recorded; a privacy notice; withdrawn gazettes marked.

**Conclusion of the balancing test.** With M1 to M7 in place, the interests of the people named in land and title notices do not override the project's legitimate interest, because the processing then reproduces public notices without adding a way to find a person. Without M2, the balance is doubtful. For designation lists the balance is not attempted; they are to be restricted (M3, in progress; due before 1 January 2027).

## 6. Residual risks

- **R1. Bulk PDFs stay public.** A determined person can download the PDFs of land and title notices and run their own OCR and name search. The project does not add that ability but does not prevent it. The project's option 3 (moving land notices to a private repository) was rejected for now as disproportionate; it remains available if counsel advises.
- **R2. Third-party copies.** Copies already taken of the public text tarballs, of the PDFs, and of the old metadata lines in the public repository's git history (which keep text checksums and links of designation PDFs) cannot be recalled. The owner decided on 8 December 2026 not to rewrite that history: the old commits hold only hashes and links, not the text itself.
- **R3. Expectations over time,** as above. Reviewed yearly.

## 7. Outcome

Schedule I(f) is relied on for the archive of ordinary personal data, on condition that M1 to M7 are in place by 1 January 2027. If any of them is not, this assessment must be revisited before that date.

## 8. Open questions for counsel

1. Can a private, non-statutory archive rely on Schedule I(e), or is Schedule I(f) the only realistic basis?
2. Does Schedule I(h)(ii) support republishing notices published by statute to the whole public, and does the expiry of the objection, claim and appeal periods weaken that expectation over time?
3. Does "archiving purposes in the public interest" (ss.6(2) and 9; Schedule II(h); Schedule V item 6(b)) extend to a private archive?
4. Do designation and proscription lists and freezing orders fall within "personal data relating to offences, criminal proceedings and convictions", and if so, which Schedule II condition could apply?
5. Can Articles 14(1)(a) and 14A, and *Rangabandara*, shape the Schedule I(f) balancing while s.40 is not in force?
