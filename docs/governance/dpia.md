# Data protection impact assessment (short form): the gazette archive

Version 1 · 8 December 2026 · Prepared without legal advice; under review by counsel. This is not a legal opinion.

Numbers in square brackets refer to the sources in the [governance README](README.md#sources); M1 to M10 are the safeguards listed there.

## 1. Is a DPIA required?

Section 24 of the PDPA requires an assessment for "systematic and extensive evaluation", systematic monitoring, or categories set by rules [1]. The project evaluates no one and monitors no one, and no rule names this processing. A DPIA is therefore probably not mandatory. It is made anyway, as evidence that the risks were assessed before 1 January 2027, because the archive holds about 25,000 notices that name private individuals and 59 gazettes that may be special-category data.

## 2. Description of the processing

See the [record of processing](record-of-processing.md), activity A. In short: a complete archive of the Government Gazette (39,576 gazettes on 4 December 2026), harvested from documents.gov.lk, stored on a server in Germany and in archives on GitHub (United States), and republished on the website, the API, the feeds and a public GitHub archive.

Scale of the measures below, counted in the archive database on 4 to 8 December 2026:

- 68,470 extracted-text files of title-only kinds, over 190 months, leave the public text tarballs (M2);
- 59 designation lists with 168 PDFs, spread over 126 public releases, leave the public archive (M3).

## 3. Necessity and proportionality

Set out in the [legitimate interest assessment](legitimate-interest-assessment.md), §4 and §5. In summary: storing and republishing the official text is necessary for the archive's purposes; search by person, public bulk text of title-only kinds and public copies of designation lists are not, and are being removed (M2 and M3, due before 1 January 2027; see the [status table](README.md#the-safeguards-and-their-state)).

## 4. Risks

Likelihood and severity are judged on a three-step scale (low, medium, high), before and after the measures.

| # | Risk to the people named | Before | Measures | After |
|---|---|---|---|---|
| 1 | **Name search over bulk text.** Anyone can download the public monthly text tarballs and search them for a person, linking them to land and parcel details across years. | Likelihood high; severity medium | M1 (no body search on the site, API or feeds), M2 (text of title-only kinds out of the public tarballs; checksums no longer published), M4 (gazette pages not indexed) | Likelihood low; severity medium |
| 2 | **Special-category data in designation lists.** Lists that may relate to offences, republished with no Schedule II condition clearly available. | Likelihood medium; severity high | M3 (metadata and the documents.gov.lk link only; PDFs out of the public archive; the API redirects to the publisher) | Likelihood low; severity medium |
| 3 | **Exposure of requesters.** Privacy and takedown requests made through public GitHub issue forms reveal the requester's identity and concern. | Likelihood medium; severity medium | M5 (private email channel; public forms for corrections only), M6 (one month, +2 with notice, free, reasons recorded) | Likelihood low; severity low |
| 4 | **Re-identification through parcel details.** Parcel, lot and village details help locate a person, or help an attempt at land fraud. | Likelihood low; severity medium | M1 and M2 reduce discovery by name; M4 reduces discovery by search engines. The PDFs remain public (residual risk R1). | Likelihood low; severity medium |
| 5 | **Incidental data about children** named as heirs or claimants. | Likelihood low; severity medium | As for risk 4; requests handled case by case (M5, M6). | Likelihood low; severity low to medium |
| 6 | **Loss of control over transfers.** Storage in Germany and the United States without reviewed processor terms or the Authority's transfer instruments. | Likelihood medium; severity low | M10 (processor terms reviewed or adequacy recorded); tracking the Authority's directive under s.26(2) [2][12] | Likelihood low; severity low |

## 5. Residual risk

- **R1. Bulk PDFs stay public.** Someone can still download the PDFs of land and title notices and build their own name search. The project does not offer it, and the notices themselves are public by law [7][8].
- **R2. Copies already made.** Copies of the public text tarballs and PDFs taken before the measures, and old metadata lines kept in the public repository's git history, cannot be recalled.

The overall residual risk, with M1 to M7 in place, is judged **low to medium** and acceptable for an archive of official public notices. If M2 or M3 is not complete by 1 January 2027, the residual risk is **high** for risks 1 and 2, and this assessment must be revisited.

## 6. Review

This assessment is reviewed once a year, when counsel advises, and when the processing changes: a new kind of document, a new recipient or processor, a new place of storage, or a request that shows a risk not listed here.

## 7. Sign-off

| Role | Name | Date | Decision |
|---|---|---|---|
| Owner, for the controller | | | |
| Counsel review | | | Pending |
