# Privacy request replies

Version 1 · 18 December 2026 · Prepared without legal advice; under review by counsel. This is not a legal opinion.

Email templates the operator sends from the privacy address, **privacy-lanka-data-layer@prabhavalabs.com**, when someone asks about personal data in the gazette archive. They follow the [privacy notice](https://lanka-data-layer.prabhavalabs.com/privacy) and the [Terms](https://lanka-data-layer.prabhavalabs.com/terms#rights); if the site's text changes, change these templates with it. The address itself is defined once in the code, in `web-v2/src/lib/legal.ts` (`PRIVACY_EMAIL`). Numbers in square brackets refer to the sources in the [governance README](README.md#sources); M1 to M10 are the safeguards listed there.

## How to use them

- **Reply from the privacy address only.** Never move a request about personal data to a public GitHub issue, and never quote one there.
- **Fill in every `[PLACEHOLDER]`** and delete the lines marked *optional* that do not apply. Write in the language the person wrote in where you can; the English text of the privacy notice is the authoritative one.
- **Keep the reference number** in the subject line of every message about the same request: `[LDL-PRIV-YYYY-NNN]`, numbered in the order requests arrive.
- **Log each request** in the operator's private request log: reference, date received, deadline, any extension and its reason, the outcome, and the reasons for a refusal (s.17(3) [1]). The public transparency log records only the date, the kind of requester and the outcome, never a name or contact detail.

### The deadlines

| Step | When | Template |
|---|---|---|
| Acknowledge | Within **2 business days** of receipt | 1 |
| Ask for proof of identity, if needed | In the acknowledgement or soon after; the deadline does not stop | 2 |
| Answer | Within **one month** of receipt (s.17(1) as amended by Act No. 22 of 2025 [2]) | 4 to 8 |
| Extend, if needed | Before the one-month deadline, by **up to two further months**, with the reasons | 3 |

- **Counting a month.** The deadline is the same day of the next month as the day the request arrived: received 15 January, answer by 15 February. If the next month has no such day, use its last day: received 31 January, answer by 28 February (29 in a leap year). An extension counts the same way from the first deadline.
- **When it arrives.** A request arrives on the day the email reaches the privacy address, whatever the time.
- **Proof of identity.** The privacy notice says the deadline runs from the day we received the request. Ask for proof early, so that a late reply does not run the deadline down.
- **Free of charge.** Never ask for a fee (s.17 as amended [2]).
- **Extensions need a reason.** Extend only where the request is complex or there are many requests, and say which.

## 1. Acknowledgement

Send within 2 business days of receipt.

```text
Subject: Your privacy request [LDL-PRIV-YYYY-NNN]

Dear [NAME],

Thank you for your email of [DATE RECEIVED] about [RECORD: a gazette number, a page address, or "personal data about you"].

We have logged it as request [LDL-PRIV-YYYY-NNN]. Please keep this number in the subject line if you write again.

We will answer by [DEADLINE: one month after DATE RECEIVED]. If your request is complex, or we receive many requests at the same time, we may need up to two further months; if so, we will tell you before [DEADLINE] and explain why. There is no charge.

[Optional, for anything that looks like personal data:] While we review your request, we have taken [WHAT: the extracted text / the page / the record] offline from our website, API and downloads.

[Optional, if proof of identity is needed: add template 2 here.]

You can read how we handle personal data in our privacy notice: https://lanka-data-layer.prabhavalabs.com/privacy

Yours sincerely,
Prabhava Labs, operator of Lanka Data Layer
privacy-lanka-data-layer@prabhavalabs.com
```

## 2. Request for proof of identity

Use only when the answer would disclose or change data about a specific person, and you cannot otherwise be reasonably sure the requester is that person. Ask for the least that settles it.

```text
Subject: Your privacy request [LDL-PRIV-YYYY-NNN]: please confirm who you are

Dear [NAME],

Your request concerns personal data about [a named person / you]. Before we [give you that data / change or remove it], we need to be reasonably sure that we are dealing with that person, or with someone entitled to act for them. This protects them from someone else asking in their name.

Please reply to this email with [ONE OF: a copy of the page of your identity card or passport that shows your name, with the number and photo covered if you wish / a letter or document that shows your name together with the land lot or village named in the gazette / if you act for someone else, their written authority and proof of your own identity].

Please do not send more than this. We use it only to confirm your identity for this request, and we delete it once we have [checked it / closed the request].

Our deadline to answer is still [DEADLINE], counted from the day we received your request. If we have not heard from you by then, we will write to tell you that we could not act on the request, and why.

Yours sincerely,
Prabhava Labs, operator of Lanka Data Layer
privacy-lanka-data-layer@prabhavalabs.com
```

## 3. Extension notice

Send **before** the one-month deadline. The extension may not exceed two further months.

```text
Subject: Your privacy request [LDL-PRIV-YYYY-NNN]: more time needed

Dear [NAME],

We told you that we would answer your request of [DATE RECEIVED] by [DEADLINE]. We need more time, and we will now answer by [NEW DEADLINE: no more than two months after DEADLINE].

The reason is [ONE OR BOTH OF: your request concerns [NUMBER] gazettes, and we must check each record and every copy we derived from it / we have received an unusually large number of requests at the same time, and we answer them in the order they arrived].

[Optional:] Meanwhile, [WHAT] stays offline from our website, API and downloads.

The Personal Data Protection Act No. 9 of 2022, section 17 as amended by Act No. 22 of 2025, allows this extension. There is still no charge.

Yours sincerely,
Prabhava Labs, operator of Lanka Data Layer
privacy-lanka-data-layer@prabhavalabs.com
```

## 4. Access: completed

```text
Subject: Your privacy request [LDL-PRIV-YYYY-NNN]: the data we hold about you

Dear [NAME],

You asked what personal data we hold about you. This is our answer.

What we hold. [EITHER: Your name appears in [NUMBER] gazettes in our archive: [LIST: gazette number, date, title, and what the gazette says about you, for example "named as a claimant to lot 12, [village]"]. / We searched our archive and database for [THE DETAILS YOU GAVE] and found no personal data about you.]

For each gazette we hold the PDF as published by the Department of Government Printing, the text extracted from it, and metadata (number, date, title, issuing body, the places named in the title, and its kind). [Attached is a copy of the extracted text for each gazette listed above.]

Why. We keep the archive for transparency of state action, in particular on land; as a lasting record of the Gazette; and for the accountability of public bodies. Our legal basis is legitimate interests (Schedule I, item (f), of the Act).

Where it comes from. The Government Gazette, as published at documents.gov.lk.

Who receives it. The general public, through our website, API, feeds and public archive on GitHub; and our processors Hetzner (Germany) and GitHub (United States). [For a land, title-settlement or designation gazette:] The text of this gazette is not searchable on our site and is not in our public text files. [For a designation list:] We show this gazette by title and a link to documents.gov.lk only, and do not publish its PDF.

How long. We keep the archive indefinitely as a historical record, as section 9 of the Act allows.

Your other rights. You can ask us to correct this data, to erase it, or you can object to our processing of it. Our privacy notice explains each right: https://lanka-data-layer.prabhavalabs.com/privacy#rights

If you are not satisfied with this answer, you can complain to the Data Protection Authority of Sri Lanka (https://www.dpa.gov.lk).

Yours sincerely,
Prabhava Labs, operator of Lanka Data Layer
privacy-lanka-data-layer@prabhavalabs.com
```

## 5. Rectification: completed

```text
Subject: Your privacy request [LDL-PRIV-YYYY-NNN]: corrected

Dear [NAME],

You told us that [WHAT WAS WRONG, for example "your name was extracted as X in gazette 2412/08"].

We have corrected [WHAT WE CHANGED: the extracted text / the metadata / the person page] on [DATE]. The correction shows on our website, API and downloads from [DATE / now].

[If the error is in the official text itself:] The error is in the gazette as the Department of Government Printing published it, so we cannot change the PDF: it is an exact copy of the official text. We have [added a note to the record that shows the correction / linked the record to the correcting gazette No. [NUMBER]]. A correction of the official text itself has to come from the Government Printer, usually as a later gazette.

If you are not satisfied with this answer, you can complain to the Data Protection Authority of Sri Lanka (https://www.dpa.gov.lk).

Yours sincerely,
Prabhava Labs, operator of Lanka Data Layer
privacy-lanka-data-layer@prabhavalabs.com
```

## 6. Erasure: completed

Use when the request is upheld in full, or upheld by restriction rather than deletion. If it is refused, use template 8.

```text
Subject: Your privacy request [LDL-PRIV-YYYY-NNN]: our decision

Dear [NAME],

You asked us to erase personal data about you in [RECORD].

Our decision: [CHOOSE ONE]

[Erased:] We have erased [WHAT] from our website, API, downloads and archive on [DATE], together with anything we derived from it. Copies in our backups expire on their normal schedule and are not restored.

[Restricted:] The data is in an official text, and we keep official texts as a public record. We weighed your request against the public interest in that record. We have [WHAT: removed the gazette from our search and from person pages / shown it by title and a link to documents.gov.lk only / removed its extracted text] on [DATE]. The PDF of the gazette stays in the archive as published.

The reasons for our decision are: [REASONS].

We cannot reach copies outside our control, such as documents.gov.lk itself, other mirrors, search engines, or files that people downloaded earlier.

If you are not satisfied with this decision, you can complain to the Data Protection Authority of Sri Lanka (https://www.dpa.gov.lk) under section 19 of the Act. Its decisions can be appealed to the Court of Appeal.

Yours sincerely,
Prabhava Labs, operator of Lanka Data Layer
privacy-lanka-data-layer@prabhavalabs.com
```

## 7. Objection: completed

Use when the objection is upheld. Assess each objection for the person's case against the [legitimate interest assessment](legitimate-interest-assessment.md). If it is refused, use template 8.

```text
Subject: Your privacy request [LDL-PRIV-YYYY-NNN]: your objection

Dear [NAME],

You objected to our processing of personal data about you in [RECORD], because [THEIR REASONS, in brief].

We rely on legitimate interests to keep the archive, so we weighed your reasons against our interest for your case. We agree that your interests should prevail here. From [DATE] we have [WHAT: stopped showing the record / removed it from search and from person pages / shown it by title and official link only / removed its extracted text], and anything we derived from it.

[If the PDF stays:] The PDF of the gazette stays in the archive as published, because [REASON]. If you want us to consider removing it as well, reply to this email and say why.

If you are not satisfied with this answer, you can complain to the Data Protection Authority of Sri Lanka (https://www.dpa.gov.lk).

Yours sincerely,
Prabhava Labs, operator of Lanka Data Layer
privacy-lanka-data-layer@prabhavalabs.com
```

## 8. Refusal, in full or in part

Every refusal gives the reasons, and the same reasons go into the request log (s.17(3) [1]). Grounds the Act recognises include that the processing is lawful (so s.16 does not require erasure), and "the rights and freedoms of other persons under any written law" (s.17(2) [1]).

```text
Subject: Your privacy request [LDL-PRIV-YYYY-NNN]: our decision

Dear [NAME],

You asked us to [WHAT THEY ASKED] in [RECORD].

We have decided [not to do this / to do only part of it: WHAT WE DID].

Our reasons are:
[REASONS, in plain words. For example:]
- The data is in a gazette that the law required to be published so that the public could see it, and we keep the Gazette as a public record. We process it lawfully, on the basis of our legitimate interests, so section 16 of the Act does not require us to erase it.
- We weighed your reasons against the public interest in the record and found that the record should stay. [WHY, for this case.]
- We already protect the people named: this gazette cannot be found by a person's name on our site, its text is not in our public files, and search engines are asked not to index it.

[Optional:] What we have done instead: [WHAT].

We have recorded these reasons with your request.

If you are not satisfied with this decision, you can complain to the Data Protection Authority of Sri Lanka:
https://www.dpa.gov.lk
under section 19 of the Personal Data Protection Act No. 9 of 2022. The Authority's decisions can be appealed to the Court of Appeal.

Yours sincerely,
Prabhava Labs, operator of Lanka Data Layer
privacy-lanka-data-layer@prabhavalabs.com
```

## 9. A request posted in public by mistake

If a privacy request arrives as a public GitHub issue, do not discuss it there. Hide any personal details in it (edit or minimise the comment, or delete the issue if it holds an ID number, an address or a phone number), then post only this, and treat the issue's date as the date received:

```text
Thank you. Requests about personal data are handled privately, not in public issues. Please email privacy-lanka-data-layer@prabhavalabs.com with the same request; we will answer from there. We have hidden the details you posted here. How we handle personal data: https://lanka-data-layer.prabhavalabs.com/privacy
```

Close the issue once the requester has written by email, or after 14 days.

## Review

These templates are reviewed with the other governance documents: once a year, when counsel advises, and whenever the privacy notice, the Terms or the request process change.
