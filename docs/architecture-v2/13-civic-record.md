# 13: The civic record: documents, the state over time, and the views on them

Status: design, 2026-11-24. Track B (documents) is being built first; tracks C and D follow.

The engine so far answers *where* and *how many*. This part answers *who governs, what was decided, and when*, and links the answers to places through the same p-codes. The Lanka Data Foundation ([opendata.lk](https://opendata.lk), [LDFLK](https://github.com/LDFLK)) shows that the demand is real. Its OpenGIN models government structure with start and end times, and its archiver has kept 28,095 extraordinary gazettes since 2015.

We take that essence and build it differently:

| | LDF today | Here |
|---|---|---|
| Storage | Neo4j + Postgres + MongoDB, no transactions across them | One Postgres, transactional, same release trains as everything else |
| Gazette harvest | Hand-copied Next.js action id (already stale on 2026-11-24) | Resolved from the site's own JavaScript on every run, re-resolved on rejection |
| Coverage | Extraordinary gazettes, English | Extraordinary and weekly gazettes, acts, bills; Sinhala, Tamil and English |
| Disappearance | An "unavailable" flag | Every upstream sighting recorded; a withdrawn document stays with `withdrawn_at` |
| Text | LLM categorisation | Text layer plus OCR in the sandbox, full-text search; LLM output only as reviewed, labelled extractions |
| Place | District names as text | Every mention resolved to a p-code, with the page and words it came from |
| Licence | CC BY-NC-SA (no commercial reuse) | Official texts are not under copyright (Intellectual Property Act No. 36 of 2003, s. 8: official texts of a legislative, administrative or legal nature); our metadata CC BY 4.0 |

## 1. Documents (track B)

### 1.1 Model

The schema is `docs` (migration `0016_documents.sql`), owned by `lanka_owner`. `lanka_ingest` writes to it and `lanka_api` reads it.

```sql
docs.collections (
  id text primary key,                 -- 'lk-gazette-extraordinary', 'lk-gazette-weekly', 'lk-acts', 'lk-bills'
  title text, publisher text, home_url text,
  licence text, licence_note text,     -- 'public-domain-official-text', 'IP Act 36/2003 s.8'
  harvest jsonb                        -- driver settings (page size, politeness)
)
docs.documents (
  doc_id text primary key,             -- stable, readable: 'gze-2515-04' (collection prefix + number)
  collection text references docs.collections,
  number text, sub_number text,        -- '2515', '04'
  issued_on date not null,
  title jsonb not null,                -- {"en": "...", "si": "...", "ta": "..."}; upstream fills all three with English today
  keywords jsonb,
  upstream_id text not null,           -- the site's uuid
  upstream_updated_at timestamptz,
  meta_hash text not null,             -- sha256 of the normalised upstream record
  first_seen_at timestamptz not null, last_seen_at timestamptz not null,
  withdrawn_at timestamptz,            -- set when a full sweep no longer lists it; cleared if it returns
  unique (collection, upstream_id)
)
docs.document_revisions (             -- append-only: every change of the upstream record
  doc_id text references docs.documents, seen_at timestamptz, meta_hash text, record jsonb,
  primary key (doc_id, seen_at)
)
docs.files (
  doc_id text references docs.documents, lang text check (lang in ('si','ta','en')),
  upstream_path text not null,         -- 'extra-gazette-content/G 48538 (E)_1794986733.pdf'
  original_name text,
  status text not null,                -- pending | ok | missing (404) | corrupt (not a PDF / unreadable) | failed (retryable)
  sha256 text, bytes bigint, pages int,   -- the blob lives at raw/<sha256> (lanka-store, Ns::Raw)
  fetched_at timestamptz, attempts int not null default 0, last_error text,
  text_status text,                    -- none | text | ocr | empty | too_large
  text_sha256 text,                    -- text/<sha>.txt: UTF-8 text, pages separated by \f
  primary key (doc_id, lang)
)
docs.search (                          -- one row per document and language with text
  doc_id text, lang text, tsv tsvector not null,   -- 'simple' config: Sinhala and Tamil have no stemmer
  primary key (doc_id, lang)
)  -- GIN index on tsv; trigram index on documents.title->>'en'
docs.harvests (                        -- one row per run, for status and incidents
  id bigserial, collection text, started_at, finished_at, mode text,  -- incremental | sweep | files
  listed int, new int, changed int, withdrawn int, files_ok int, files_failed int, error text
)
```

The text and the PDFs are blobs in the store (`raw/`, `text/`) until they are verified on GitHub; after that the store holds them only as an evictable cache, and GitHub is their system of record (§1.4, [ADR 0031](adr/0031-archive-first-storage.md)). The rows are small: about 40,000 extraordinary gazettes, each with up to three files.

### 1.2 Harvester: `lanka docs harvest <collection> [--mode incremental|sweep|files] [--since DATE] [--limit N]`

The harvester is a new module, `lanka-ingest/src/docs/`, run from the CLI and as a scheduled job.

1. **Resolve the action id.** GET the collection page (for example `https://documents.gov.lk/web/extra_gazettes`), collect its `/_next/static/chunks/*.js`, and find `createServerReference)("<id>", …, "TableDataAction")`. The id is cached in `ops` state. If a call returns anything but an RSC frame with `data`, resolve the id once more and retry. If it still fails, the run fails with `upstream_changed`, which raises a P1 incident, not silent emptiness.
2. **List.** POST to the page with `next-action: <id>` and body `[{"apiEndpoint": "<collection endpoint>", "page": n, "limit": L, "q": "", "search": "", "forwarded": {}}]`. Parse the `1:` RSC frame (`data[]`, `pagination.total`). One request runs at a time: the upstream takes about 70 s per page, so L = 200 and the timeout is 300 s.
   - `incremental` (daily): walk from page 1 until a full page has no new record and no changed `updatedAt`.
   - `sweep` (weekly): walk every page. Any document not seen gets `withdrawn_at`.
3. **Upsert.** Normalise the record and hash it. If the document is new, insert it. If the hash differs, append a revision and update the row. Either way, bump `last_seen_at`. Each file becomes a `docs.files` row with status `pending`.
4. **Files** (`--mode files`, and the tail of every run). GET `https://documents.gov.lk/api/content-file-proxy?file=<upstream_path>` with 2 requests at a time.
   - Stream the response into the store; the blob is named by its sha256.
   - Check the `%PDF-` magic and get the page count through extractd.
   - Text comes from `pdf_words`. If a page has no text layer, it gets `ocr` with `sin+tam+eng` as chosen by the file's language, capped by the sandbox's limits.
   - Write the text blob and upsert `docs.search`.
   - A 404 sets `missing`. A broken file sets `corrupt`, and its blob is still kept as evidence. A PDF over the document sandbox's input limit (`LANKA_EXTRACTD_MAX_INPUT_MB`, 200: the sandbox holds the whole document in memory) is intact, so it stays `ok` with `text_status = 'too_large'`; it is archived and mirrored like any file, is no failure, and `harvest --mode text --retry-too-large` reads it again after the limit is raised. Anything else sets `failed`, retried with backoff up to 5 times over later runs.
   - The upstream sometimes lists one PDF under two gazettes (`gze-1896-28` and `gze-1896-29` link two paths with the same bytes). Both rows stay as listed and nothing is deleted; `lanka docs duplicates` reports files shared by different gazettes (same sha256).
5. **Record** the run in `docs.harvests` and mark the source fresh (`ops`), so `/v2/status` and incidents cover it like any source.

Politeness: one listing request at a time, two file downloads, a `User-Agent` naming the project and its URL, and an honest backoff on 429 and 5xx. The first full backfill is about 200 listing pages (about 4 hours) plus about 100,000 files. It can be resumed at any point, because every step is an upsert keyed on upstream ids and blob hashes.

### 1.3 API

- `GET /v2/gazettes?q=&no=&from=&to=&kind=&type=&place=&in=&sort=&limit=&cursor=` searches the archive and `GET /v2/gazettes/{doc_id}` returns one gazette with its files in full, and `GET /v2/gazettes/feed.atom` follows a search as a feed, all under the privacy rule of §1.5 (title, number, date and place only for land and designation gazettes).
- `GET /v2/documents/{doc_id}` returns the record, its revisions, its files (status, pages, bytes, sha256, and `url`, the file's stable GitHub URL once GitHub has verified it, see §1.4) and the mentions from track C.
- `GET /v2/documents/{doc_id}/{lang}.pdf` serves the blob from the store while the store has it, with the source URL in a `Link: rel="via"` header. Once the local copy has been pruned it answers `302` to the file's GitHub URL; `404` when the file is neither local nor mirrored. `GET /v2/documents/{doc_id}/{lang}.txt` serves the text.
- `GET /v2/documents/stats?collection=&by=day|month|year` returns counts, for the calendar heatmap (track D).
- MCP: `search_documents` and `get_document`, which return text with the page number, so an assistant can quote and cite.

### 1.4 GitHub is the home of the public PDFs (ADR 0028)

The PDFs are large (about 26 GB for 108,000 files), immutable and public, so GitHub holds them and the server does not have to. The server keeps the database (every row, the search index, the civic record); the extracted text (about 3 GB) and the open-licence dataset source files follow the same pattern from ADR 0029 (below), and extracts are rebuilt on demand. `lanka docs mirror` puts each PDF in the public repository `lanka-data-layer/archive-gazettes` as **one release asset with one stable public URL**. After `lanka docs prune-local` the GitHub copy is the only copy of the PDF. [ADR 0031](adr/0031-archive-first-storage.md) extends this rule to every class of data the server holds.

**Layout.**

| Where | What |
|---|---|
| Release `gazettes-YYYY-MM-<lang>` (`en`, `si`, `ta`) | the month's PDFs in that language, one asset each, named `<doc_id>_<lang>.pdf` |
| Release `gazettes-YYYY-MM-<lang>-2`, `-3`, … | the same month and language when a release would pass 950 assets (GitHub allows 1,000). A file takes the first chunk that has room, in `(issued_on, doc_id)` order, and keeps its tag for ever, so adding files never renumbers or moves an asset |
| Release `text-YYYY-MM` | `text-YYYY-MM.tar.gz` (UTF-8 text per file, pages separated by form feeds) and `manifest-YYYY-MM.jsonl` (every file of the month: sha256, bytes, pages, source URL, and its GitHub `url`, `release`, `asset`). Refreshed whenever the month's manifest changes |
| git `metadata/documents/<year>.jsonl` | the documents and their files, each file with `{sha256, bytes, url, release, asset}`; `metadata/revisions/<year>.jsonl`, `months/<YYYY-MM>.json`, the README statistics and `.github/workflows/verify.yml` |

A file's URL is `https://github.com/<repo>/releases/download/<tag>/<doc_id>_<lang>.pdf`. It answers `302` to a signed download URL that lasts about an hour, served as an attachment and without CORS. Only the stable URL is stored and linked. The web links to it (or to `/v2/documents/{doc_id}/{lang}.pdf`, which redirects there); it never embeds the PDF cross-origin.

**What the database records** (`docs.files`, migration 0021): `mirror_repo`, `mirror_tag`, `mirror_asset`, `mirror_asset_id`, `mirror_url`, `mirror_sha256` (the hash GitHub's digest matched), `mirror_verified_at`, and `local` (the blob is still in the store). A file counts as archived on GitHub only when `mirror_verified_at` is set and `mirror_sha256 = sha256`. If the upstream bytes change later, the file is "not verified" again and is re-mirrored.

**`lanka docs mirror`.** For every `ok` file that is not verified, a few at a time (default 3):

1. The release is found or created. An asset of the right name that already has GitHub's `digest` and size equal to ours is recorded, not uploaded again. One with a wrong digest, or an upload that never completed, is deleted.
2. The local blob is re-hashed against the database, then uploaded. GitHub computes a SHA-256 `digest` for every asset, so the upload is verified without downloading it: the digest and size must equal ours. A mismatch deletes the asset and tries again, up to three times.
3. Only then is the row marked verified. A failed file is logged and counted, and the others carry on; the run exits non-zero and the next run picks the file up again.
4. After each month: the text archive and manifest (when the manifest changed), the year's metadata, the month file, the README (layout, how to verify, statistics, licence pointer) and the weekly `verify` workflow are written, committed and pushed (`data: mirror YYYY-MM`). A backfill therefore leaves one commit per month and can be stopped and restarted at any point. The old tar release of a month (`YYYY-MM`) is deleted only after every `ok` file of the month is verified in the new layout and that commit is pushed.

Flags: `--month YYYY-MM` (repeatable), `--limit N` files, `--dry-run` (reads GitHub, changes nothing), `--concurrency`, `--per-minute` and `--per-hour` (pacing), `--keep-legacy`.

**Rate limits.** GitHub's documented secondary limits are 80 content-creating requests a minute and 500 an hour, and it does not say whether asset uploads count. The mirror therefore paces release creation and every upload under both budgets by default, which means about 9 days for 108,000 files if uploads do count. With `--per-minute 0 --per-hour 0` it sends as fast as the connection allows. A `403` or `429` that reads as a rate limit (`Retry-After`, `x-ratelimit-remaining: 0`, or "rate limit", "secondary" or "abuse" in the message) pauses every worker for the time asked, or for 1, 2, 4, 8 and then 15 minutes, and the request is retried up to eight times. Throughput and the number of rate-limit hits are in the run report.

**Integrity on GitHub.** `.github/workflows/verify.yml` in the archive repository runs weekly (and on demand), needs no secrets, and checks every asset named in `metadata/documents/*.jsonl` and `months/*.json` against GitHub: it must exist, be fully uploaded, and have the recorded size and `sha256:` digest. A mismatch or a missing asset fails the workflow. The mirror keeps the workflow and its script up to date.

**`lanka docs prune-local [--dry-run] [--month …] [--limit N]`.** Deletes a PDF's raw blob from the store only when every `docs.files` row that points at it is an archived file that is verified with a matching hash, and nothing else references the blob (no `ops.artifacts` row, no portrait). It touches nothing else (not the text, not other raw blobs), sets `local = false`, and reports the bytes freed. It is run by the owner; the scheduled job runs it only when `LANKA_ARCHIVE_AUTOPRUNE=1`.

**Read-through.** Engine code that needs the bytes of a gazette (civic extraction, text re-extraction) asks `docs::readthrough::pdf(pool, store, doc_id, lang)`. When the blob is not in the store it is fetched from the file's stable GitHub URL, its SHA-256 and size are checked against the database (a mismatch is refused and nothing is cached), and it is stored again with `local = true`, where the next prune finds it. A file that is neither local nor verified on GitHub fails with a clear error. Evidence pages of the dataset pipeline read `ops.artifacts` inputs, not docs PDFs, and are not affected.

**Autonomy.** The worker's scheduler tick enqueues one `maintenance` job a day (`LANKA_ARCHIVE_AT`, default 01:30 UTC; `LANKA_ARCHIVE_ENABLED=0` turns it off): incremental harvest (list, fetch, extract text) → text for files that still lack it → excerpts and the government-to-places step → mirror → prune of the mirrored months when `LANKA_ARCHIVE_AUTOPRUNE=1`. Only the mirror, the dataset-source mirror and the prune need `LANKA_ARCHIVE_GITHUB_TOKEN`: without it they are skipped (`"mirror": {"skipped": "no_token"}` in the job result, shown on the status page as the GitHub mirror being off) and the job still succeeds, so new gazettes are picked up before any bot account exists. It needs `git` and `gh` on the host that runs the worker.

**Restore.** The PDFs come back from the stable URLs (the read-through does it one file at a time); the database comes back from its state snapshot in `archive-private` ([07 §6](07-operations.md#6-backups-and-recovery), [ADR 0031](adr/0031-archive-first-storage.md)). The mirror's `months/*.json` and `metadata/*` in git are a second copy of the metadata, but no command imports it.

#### Gazette text on GitHub (ADR 0029)

The extracted text (`Ns::Text`, about 3 GB) is read only by the civic jobs and the mirror, never by the web (search is the `docs.search` tsvector in the database). The month's tarball `text-YYYY-MM.tar.gz` of the release `text-YYYY-MM` (§1.4 layout above) is the GitHub copy, with `manifest-YYYY-MM.jsonl` listing every member and its text sha256.

- **Verified** = GitHub's digest and size of the tarball equal the sha256 and size of the tarball built from our own blobs (the tarball is deterministic: sorted names, mtime = issue date, no ownership), and the manifest matched likewise. Migration 0022 records it: `docs.text_archives` (one row per month: url, sha256, bytes, members, manifest sha256) and per file `text_mirror_month`, `text_mirror_sha256` (the text sha256 that is a member), `text_mirror_verified_at`, `text_local`. A file's text is verified only while `text_mirror_sha256 = text_sha256`; re-extracting a file makes it unverified again.
- **Recognising existing releases.** `lanka docs text-verify [--month …] [--record] [--upload] [--dry-run]` rebuilds the tarball and manifest and compares them with the release. A match is recorded (`--record`) without uploading anything; a mismatch is reported (`mismatch`) and, with `--upload`, replaced. Before it replaces a public tarball, `--upload` puts the month's title-only text in the private archive (`LANKA_ARCHIVE_PRIVATE_REPO`, ADR 0032) and refuses unless every such text is verified there; it holds that text on the server instead only when no private archive is configured or GitHub says the configured one is not private. `lanka docs mirror` does the same for every month it handles. It touches no git. The check of 2026-12-04: `text-2022-03` (971 files, 4.1 MiB) and `text-2026-11` (248 files, 475 KiB) matched on both assets.
- **Read-through.** `docs::textmirror::text_bytes(pool, store, sha)` is the only way engine code reads `Ns::Text` for documents (`civic discover`, `extract`, `persons`, the mirror's own rebuild). Missing blob → download the month's tarball from `docs.text_archives.url`, check sha256 and size, extract every member that a verified row expects, check each member's text sha256, cache them, mark `text_local = true`. A bad tarball or member is refused; a text no verified tarball holds is an error. `lanka docs text <doc_id> --lang en` prints a file's text through it.
- **Prune.** `lanka docs prune-local --text [--no-pdf] [--month …] [--dry-run]` deletes a text blob only when every `docs.files` row that uses it has `text_mirror_verified_at` set with `text_mirror_sha256 = text_sha256` and its month's tarball is recorded. The daily job does it for the months it just verified when `LANKA_ARCHIVE_AUTOPRUNE=1`.

**Title-only kinds stay private (ADR 0032).** *Being built, due before 1 January 2027; none of this paragraph is deployed yet (see the [status table](../governance/README.md#the-safeguards-and-their-state)).* The text of the title-only kinds of §1.5 (and of a gazette whose kind is not set yet) will not be published: it will go to the private repository `lanka-data-layer/archive-private`, release `text-YYYY-MM`, with the same asset names as the public ones, recorded in `docs.text_archives` with `scope = 'private'` (migration 0030, not yet written). The public tarball and manifest of a month will hold only the members of the other kinds, and the public metadata lines will omit the text checksum of title-only kinds. A title-only text will be evicted from the server only once it is verified in a private tarball, and read back through the authenticated API. Without a configured private repository it stays on the server and is uploaded nowhere. The PDFs of the restricted kinds (designation lists) will likewise go to private releases `gazettes-restricted-YYYY` of the same repository, and their public metadata lines will carry no `url`, `release` or `asset`. The daily mirror routes by kind: a PDF of a restricted kind goes only to that private release (held on the server when no private archive is usable), a PDF whose gazette has no kind yet is uploaded nowhere until it is classified, and the job result counts the restricted PDFs still in the public archive (`restricted_public`). Those are moved by two owner steps: `lanka docs restrict --stage` copies them to the private archive (verified against GitHub's digest), writes the deletion plan `restricted-public-assets-YYYYMMDD.jsonl` to the private release `restricted-plans`, and only then re-points the rows; `lanka docs restrict --delete-public --plan <asset>` deletes exactly the planned public assets, each after re-checking its kind, that no row points at it, its private copy and its digest. A PDF evicted from the server is read back from the private archive through the authenticated API.

#### Dataset source files on GitHub (ADR 0029)

The raw artifacts of the other datasets (`ops.artifacts`; not gazette PDFs, not portraits) go to the public repository `lanka-data-layer/archive-sources`, only for sources whose licence is on the allowlist (ADR 0029 §5). `lanka sources plan` prints the counts and bytes per licence bucket.

| Where | What |
|---|---|
| Release `<source id>` (`-2`, `-3`, … past 950 assets) | one asset per file, named `<first 12 hex of the sha256>-<original name>.<ext>` |
| git `metadata/<source id>.jsonl` | per file: `artifact_id`, `sha256`, `bytes`, `media_type`, `edition`, `upstream_url`, `fetched_at`, `licence`, `release`, `asset`, `url` |
| git `NOTICE.md`, `README.md`, `.github/workflows/verify.yml` | licence and attribution per source, layout and statistics, the weekly digest check |

- **Database** (`ops.artifacts`, migration 0022): `mirror_repo`, `mirror_tag`, `mirror_asset`, `mirror_asset_id`, `mirror_url`, `mirror_sha256`, `mirror_verified_at`, `local`.
- **`lanka sources mirror [--source X]… [--limit N] [--dry-run] --repo-dir DIR`**: the steps of `lanka docs mirror` per artifact (adopt a matching asset, replace a wrong one, upload and verify GitHub's digest and size), same pacing and back-off (`gh.rs`); after each source the metadata, NOTICE, README and workflow are committed and pushed (`data: mirror <source>`).
- **Read-through**: `srcarchive::readthrough::ensure_local` (URL, sha256, size checked, `local = true`). The ingest pipeline links a verified-on-GitHub artifact without downloading it when upstream says `304`, and reads it back just before extraction or grid building; evidence sheets and `lanka extract propose` read through it.
- **`lanka sources prune-local [--source X] [--dry-run]`**: deletes a source file only when its artifact is verified (`mirror_sha256 = sha256`) and no `docs.files` row or portrait points at the blob.

#### Extracts on demand (ADR 0029)

Deterministic extracts (`Ns::Extract`) are derived and are not copied to GitHub; extracts that cannot be rebuilt (reviewed, OCR, LLM, manual) are mirrored to `archive-private`, release `extracts` (migration 0028, [ADR 0031](adr/0031-archive-first-storage.md)). `extract` reads archived files only, so a missing blob is recomputed from the extract's artifacts and adopted only if its sha256 equals `ops.extracts.sha256`; re-standardise (`load_stored`) does this transparently. `lanka sources prove-extracts [--source X] [--limit N] [--dry-run]` rebuilds in memory and records `rebuild_verified_at` and `rebuild_extractor_ver`; `lanka sources prune-extracts [--dry-run]` deletes only proven extracts whose connector is still at the version that wrote them, whose artifacts are local or verified on GitHub, and that are not reviewed or corrected (`approved_at`, `parent_id`, a child) or read by a non-deterministic reader (only `calamine`, `scraper`, `pdftotext` count). An extract that does not reproduce bit-identically stays.

**Server sync** (how the first server was seeded from the Mac; a new server is now rebuilt from the archive, [07 §9.13](07-operations.md#913-rebuilding-a-server-from-the-archive)). `infra/v2/sync-store.sh` leaves out the PDFs, the text verified on GitHub, the source files verified on GitHub and the proven extracts (lists generated from the database); everything not yet verified, and every source file that cannot be published, is still sent. The environment of the daily job gained `LANKA_ARCHIVE_SOURCES_REPO` and `LANKA_ARCHIVE_SOURCES_DIR`.

### 1.5 Search and alerts (migration 0024)

One query over the archived gazettes, behind `GET /v2/gazettes` (the page `/gazettes`), the feeds and `lanka docs search`. It replaces the sketch of `GET /v2/documents?q=` in §1.3.

**Privacy rule (decided and published in the Terms: we offer no search for private individuals).** Gazette categories that carry private personal data are found by **title, number, date and place only, never by body text**:

| Kind (`docs.documents.kind`) | About | Body text searchable |
|---|---|---|
| `land_acquisition` | land acquisition notices (about 9,400) | no |
| `land_title_settlement` | land title settlement notices (about 15,600; the Department's own typos, `Tittle`, `Tile`, `Settleemnt`, are covered) | no |
| `designation_lists` | designation and proscription lists, consolidated lists, freezing orders (59 on 2026-12-08); also to be restricted to title and official link only (in progress; below) | no |
| `elections`, `appointments`, `regulations`, `other` | everything else of the extraordinary gazettes | yes |
| `act`, `bill` | Acts of Parliament and Bills: public law (§1.6) | yes |
| `weekly_general`, `weekly_provincial` | the weekly gazette's Part I Section (I) General and Part IV(A) Provincial Councils (§1.6) | yes |
| `weekly_local`, `weekly_advertising`, `weekly_trade_marks`, `weekly_legal`, `weekly_lands`, `weekly_other` | the other sections of the weekly gazette, and any section the engine does not know (§1.6) | no |

The rule is enforced in four places, so a mistake in one does not break the promise:

1. `registry/docs/kinds.yaml` derives the kind from the English title (first matching rule wins, `other` is the fallback). A body safety net moves a gazette with a vague title into a title-only kind when the start of its text says so (never out of one). The engine refuses a rules file that marks one of the three kinds as searchable.
2. The body text of a title-only gazette is **not in the search index**: `lanka docs excerpts` deletes its `docs.search` rows, and `index_text` does not insert them. It has no `search_excerpt` either (the excerpt stays NULL, and the text is not even read).
3. `docs.documents.body_searchable` is false for those kinds and for anything not classified yet (the column defaults to false, so a gap is closed on the safe side). A check constraint makes `body_searchable = true` impossible for them.
4. The search query reads the body index and the excerpts only `WHERE d.body_searchable`, and a title-only gazette gets no snippet. The feeds apply the same rules, and so does the single-gazette read (`GET /v2/gazettes/{doc_id}`), which returns an excerpt only `WHERE d.body_searchable` and, as a second check in code, never for a `restricted` gazette.

**Beyond search (ADR 0032).** From 1 January 2027 the Personal Data Protection Act applies, and the promise above must hold outside the search too (08 §6.1). These rules are being built and are due before 1 January 2027; the [status table](../governance/README.md#the-safeguards-and-their-state) records which of them are deployed. Until then the public archive still holds the text and the designation-list PDFs, and the pages carry no `noindex`.

- **No public text.** The text of a title-only kind, or of a gazette whose kind is not set yet, is never in a public text tarball, manifest or metadata line, and its text checksum is not published. It is kept in the private archive (§1.4). *Being built.*
- **Restricted kinds.** `RESTRICTED_KINDS = ["designation_lists"]`, a subset of the title-only kinds. Their PDFs are never in the public archive; the site and the API show their metadata and the documents.gov.lk link (`files[].host = "publisher"`), and `GET /v2/documents/{doc_id}/{lang}.pdf` redirects to the publisher instead of serving a copy. *Being built; the API change was approved by the owner on 8 December 2026.*
- **Search engines.** The `/gazettes` pages carry `noindex, nofollow` (`X-Robots-Tag` from nginx and a robots meta tag). `robots.txt` does not block them, so crawlers see the noindex. *Being built.*
- **Requests** about personal data are to be private, by email, answered within one month (+2 with notice), free of charge, with the public forms kept for corrections only. *Being built: the privacy email address is not yet published.*

**Data (`lanka docs excerpts [--all] [--limit N] [--dry-run]`).** For every file `docs.files.search_excerpt` holds about the first 1,500 cleaned characters of its text (whitespace collapsed, control characters dropped, the gazette heading up to `(Published by Authority)` skipped), so serving never reads a text blob while the text moves to GitHub (ADR 0029). `excerpt_sha256` records the `text_sha256` the excerpt came from, which makes the command idempotent (a file is done when the two are equal, a gazette when `kind` and `place_codes` are set) and lets it notice re-extracted text; `--all` recomputes everything after the rules changed. The text is read through `textmirror::text_bytes`, so the command works while the text is on the server and after it moved to GitHub; run it **before** `prune-local --text`. The daily `docs_archive` job runs it right after the text step and before the mirror and the prune, and a failure there never stops the archive (the next run catches up).

The text of a Sinhala or Tamil file is converted to Unicode before the excerpt is cut and before the body index is built (`lanka_core::legacy_script`, see Sinhala and Tamil text below); an excerpt is kept only when at least 20% of its letters are in the script of the file's language after the conversion. A file that stays unreadable (a font the converter does not know, text with no letters) has no excerpt; it is not hidden for it, `text_coverage` says how many are searchable. `--all` also rewrites the `docs.search` row of every Sinhala or Tamil file whose text the converter changed, from the converted text (the stored text blob is never touched), and only for a gazette that is searchable by body: the title-only rules above apply unchanged, and the rewrite goes through `index_text`, which refuses a title-only gazette. A converted file of a gazette with a vague title (`other`) and no English text is not made searchable (`withheld_unverified` in the report): the body safety net reads English, so nothing could confirm that such a gazette is not a land notice. The first run after the converter shipped needs `--all`, because a file whose excerpt was NULL for its legacy font counts as done.

**Places (`docs.documents.places`, `place_codes`).** The district, divisional secretariat and province named in a title (`Land Acquisition - Mirissa, Weligama D/S Division, Matara District`) are matched to the admin units (spelling variants such as `Hambanthota` match, an ambiguous name is skipped, never guessed). `places` lists them (names only, never people); `place_codes` holds their p-codes and those of every ancestor, so `place=LK32` (Matara District) finds the notices of its divisions. NULL means not derived yet, an empty array means the title names no place.

**`GET /v2/gazettes`.**

| Param | Meaning |
|---|---|
| `q` | words in `websearch` syntax (quotes, `-`, `or`); at most 200 characters and 12 words. Matched in the title, or in the body of a gazette that is not title-only (one language's text). A bare `2412/08` is a number search (`detected.number`). |
| `no` | gazette number: `2412/08`, `2412-08`, `gze-2412-08`, `2412` (exact) or a part such as `241` |
| `from`, `to` | issued on or after / on or before (`YYYY-MM-DD`) |
| `kind` | comma list of kinds (the extraordinary kinds above, `act`, `bill` and the `weekly_*` sections) |
| `type` | comma list of `extraordinary`, `weekly`, `act`, `bill`, or `all`: which collections are searched (§1.6). **Left out it is `extraordinary`**, as the search always was; a search that names `kind`s without `type` covers the types of those kinds. |
| `place` | a p-code (`LK21`, levels 1 to 4) or a place name in English, Sinhala or Tamil. Matched on `place_codes`, and the names of the unit in all three languages in titles and excerpts. An unknown p-code is a 404. |
| `in` | `en`, `si` or `ta`: only gazettes with a PDF in that language, matched in that language |
| `sort` | `new`, `old`, `best` (default `best` with `q`, else `new`). `best` is a title hit, an excerpt hit, `ts_rank` of both and a recency term (a gazette loses about two thirds of it in 3 years). |
| `limit`, `cursor` | `limit` is the page size, 1 to 50 (default 20; above 50 is 400 `invalid_parameter`). `cursor` is the opaque cursor of `links.next` of the previous page, valid only with the same filters (else 400 `invalid_cursor`). Only the first 5,000 results can be paged: `links.next` is null past them (narrow the search). There is no `page` (ADR 0030 §5: `page=` is 400 `unknown_parameter`). |

The response is a cursor-paged collection (ADR 0030): `data` is the array of the page's items; paging is in `meta.page` (`limit`, `returned`, `total` = every match, `next_cursor`) and `links.next` (plus `Link: <…>; rel="next"` and `X-Total-Count`). Two additive meta members describe the whole search: `meta.search` = `total`, `total_is_estimate`, `restricted_in_scope` (title-only gazettes checked by title only for this query), `detected {number, script}`, `exact` (the gazette when `no` names exactly one) and `place` (what `place` expanded to); `meta.facets {type, kind, year, language}` (counts over all matches; `type` counts the types searched). Every item has `doc_id`, `type`, `number` (`28/2026` for an Act or a Bill, null for a section of the weekly gazette), `issued_on`, `title {en, si, ta}` (`si` and `ta` are null when the publisher only repeated the English title), `untitled`, `kind`, `restricted` and `restricted_reason` (`private_data` or `unclassified`), `places`, `languages`, `files[] {lang, status, pages, bytes, host (github, publisher or local, or null), url (the stable GitHub URL once verified; for `publisher`, a designation or freezing-order list, the documents.gov.lk URL), href (/v2/documents/{doc_id}/{lang}.pdf), text (text, ocr, none), searchable}`, `matched_in` (`body`, `title`, `number`, `place`), `snippet`, `cited_by` and `score`. `snippet` is `{lang, source (excerpt or title), page, segments [{t, hit}]}`: plain text, never markup; `ts_headline` over the excerpt, falling back to the title; **always null when `restricted`**.

**`GET /v2/gazettes/meta[?type=]`** returns, for the types asked for (default extraordinary), the totals, the newest gazette, the kinds with their counts and whether they are title-only, `restricted_total`, the mirrored PDFs, `types` (every type with its count, newest and oldest date, whatever `type` asked for) and **`text_coverage` per language** (`files` in searchable gazettes, `searchable` of those, `restricted_files`).

**`GET /v2/gazettes/{doc_id}`** returns one document of any type (same envelope; the payload has `type`). `doc_id` is `gze-2412-08`, `gzw-2026-11-27-s1`, `act-2026-28` or `bill-2026-092`; for an extraordinary gazette the number forms `2412/08` and `2412-08` (and a sub-number without its zero, `2412/8`) are accepted too, a slash sent as `%2F`. Unknown ids, withdrawn gazettes and malformed references are `404` with a hint (`no such gazette: use an id like gze-2412-08, or a number like 2412/08`). The payload has the item fields of the search (`doc_id`, `number`, `issued_on`, `title {en, si, ta}`, `untitled`, `kind`, `kind_label`, `restricted`, `restricted_reason`, `withdrawn`, `places`, `languages`, `cited_by`) without the search-only `matched_in`, `snippet` and `score`, plus `place_codes` (the p-codes of the places and of their ancestors), `related` (`[{rel: "cited_by", type, href}]`: the civic instruments that use the gazette; the gazettes it amends are not served yet; for an Act `{rel: "bill", doc_id, label, href}` and for a Bill `{rel: "act", …}`, §1.6) and `files[]`: the search fields (`lang`, `status`, `pages`, `bytes`, `host`, `url`, `href`, `text`, `searchable`) plus `sha256` (hex SHA-256 of the PDF, null until fetched) and `excerpt` (about the first 1,500 characters of that language's text, plain text, never markup). **The privacy rule holds here too** (§1.5, rule 4): for a `restricted` gazette every `excerpt` is null and no body text of any kind is returned; the files, their sizes and their hashes are metadata of the PDF and stay. `Cache-Control: public, max-age=3600`, `ETag` (a hash of the body) and `304` on conditional requests, like the feed. The page `/gazettes?doc=<doc_id>` reads this endpoint for the SHA-256 of each file and the excerpt; against an engine without the route it falls back to the search.

**Sinhala and Tamil text.** The extracted text of the Sinhala and Tamil PDFs is mostly in legacy font encodings, not Unicode: the government press PDFs embed fonts whose text layer holds glyph codes that read as ASCII and Latin-1 noise. `lanka_core::legacy_script` (a pure module, no I/O) converts it. What the archive actually holds (counted over every Sinhala and Tamil file of a gazette searchable by body text, `lanka docs legacy-scan`):

| Encoding | Where | Evidence |
|---|---|---|
| **FM Abhaya** (the FM family keyboard) | almost every Sinhala file before 2024; the Sinhala heading of every Tamil gazette | `Y%S ,xld m%cd;dka;%sl iudcjd§ ckrcfha .eiÜ m;%h` = `ශ්‍රී ලංකා ප්‍රජාතාන්ත්‍රික සමාජවාදී ජනරජයේ ගැසට් පත්‍රය`; pre-composed glyphs in Latin-1 (`ú` වි, `ï` ම්, `È` දි); the kombuva `f` before its consonant |
| **Bamini** | almost every Tamil file | `tu;j;jkhdg; gj;jpupif` = `வர்த்தமானப் பத்திரிகை`; `nts;spf;fpoik` = `வெள்ளிக்கிழமை`; `n`, `N`, `i` (ெ ே ை) before the consonant, `h` ா, `;` pulli |
| Unicode | Sinhala and Tamil files of 2024 and after, and the body of some mixed files | with extraction damage: signs written twice (`පාාලන`, `திிருத்தச்`), U+FFFD inside words, a stray ZWJ, Tamil ெ ே ை left in visual order (`இலங்ைகச்`) |
| English | anywhere | acronyms, addresses (`www.documents.gov.lk`), currency codes, roman numerals |

No DL-Manel, Kaputa, Kalaham, Vanavil or TSCII text was found; a handful of files (about 0.3%) are glyph soup from other fonts (Tibetan and Myanmar code points, private-use symbols) and stay unreadable.

A file mixes these (a Sinhala FM heading, then a Unicode body; a Tamil gazette heading with Sinhala FM and Bamini on the same line), so the text is read line by line and word by word. A character-bigram model per class (English, FM, Bamini; trained on the archive's own text, tables in `legacy_script/langid_tables.rs`) and a Viterbi pass with a switching penalty decide the class of each word, so a run of words stays in one class; the matching converter rewrites it, and English, digits, roman numerals, addresses and anything already Unicode stay as they are. The converters rebuild each syllable from the glyph stream in canonical order: the kombuva moves behind its consonant and composes the split vowels (ො ෝ ේ ෞ ෛ; ொ ோ), yansaya, rakaransaya, repaya and the ligature glyphs (ක්‍ෂ, ද්‍ර, ශ්‍රී, ஸ்ரீ) are written with their ZWJ, and the glyphs the fonts draw with another sign (රු = `re`, ரி = `hp`) are read for what they are. Unicode words get the repairs above. A glyph code the tables do not know is kept as it is and counted (`unknown_glyphs` in the report). The conversion is idempotent on Unicode and never changes the stored text blob.

**Coverage (`lanka docs legacy-scan`, over the local archive: 13,694 Sinhala and 12,505 Tamil files of the gazettes searchable by body text).** The share of files whose excerpt passes the 20% script threshold: Sinhala 14.8% before, 99.9% after; Tamil 11.9% before, 99.8% after. As a check that does not depend on the converter's own tables, 89% of the words of converted Sinhala legacy text (and 70% of Tamil, whose vocabulary sample is smaller) occur in the archive's natively Unicode Sinhala (Tamil) text.

**Limits.** (1) The text layer loses some things before the converter sees them: the al-lakuna of ේ in `විශේෂ` and `ඡේදය` (the heading of every page; restored by a two-word table, the only lexical rule), spaces cut into words (`ප්‍රජාතාන්ත ක ි %`), letter-spaced tables (`i x f h d a c s`), and symbols of other fonts. These stay as noise in the index; they do not stop the rest of the line being found. (2) `:` in FM is the letter ථ; a trailing colon is read as a colon only after the page-heading word `කොටස`. (3) Bamini ௌ is read as ெ + ள (the glyph codes are the same; only `கௌரவ` is special-cased). (4) A Sinhala or Tamil search matches the converted spelling, so a word that the font draws in a non-standard way still misses. (5) English words in a Sinhala or Tamil line are told from legacy words by the model, about 97% word accuracy on mixed samples, and a wrong call garbles that word only. (6) The result is not an OCR of the page: it is the text layer, read correctly.

**Command (`lanka docs legacy-scan [COLLECTION] [--lang si|ta] [--limit N] [--samples N]`).** A dry-run report, JSON on stdout, nothing written, and only the gazettes that are searchable by body text are read. Per language: files, files readable before and after conversion, the same per encoding found (`fm-abhaya`, `bamini`, `fm-abhaya+bamini`, `unicode`) and per year, word counts by class, the most frequent unknown glyph codes, and `--samples` (default 5) converted sentences spread over the years with the legacy line next to them, to read. The fix that makes it count: `lanka docs excerpts --all` (excerpts and index), then `GET /v2/gazettes/meta` `text_coverage`.

**Alerts without accounts.** `GET /v2/gazettes/feed.atom` takes the same filters (`q`, `no`, `from`, `to`, `kind`, `place`, `in`) and returns the latest 50 matches, newest first, as Atom 1.0 (`application/atom+xml`), or RSS 2.0 with `?format=rss` (`application/rss+xml`). Entries have a stable id (`urn:lanka-data-layer:gazette:<doc_id>`), `published` (the issue date), `updated`, a link to the gazette page (`/gazettes?doc=<doc_id>`), one `enclosure` per language (the GitHub URL when verified, else the API's PDF route), the kind as category, and, for gazettes that are not title-only, the snippet in the summary. A feed's own id depends on the filters only. `Cache-Control: public, max-age=3600`, `ETag`, `Last-Modified`, and `304` on conditional requests. A feed is a plain GET: nothing about the reader is stored or logged beyond the server's normal access log. `GET /v2/qr.svg?path=/v2/gazettes/feed.atom?…` draws a QR code of one of the site's own feed links (anything else is a 400).

**Targets and checks.** p95 under 300 ms for every query on the full local database (39,576 gazettes, 40,000 index rows): about 3 to 130 ms, the slowest being a common word (`health`) and the unfiltered list. The expensive parts are kept off the hot path on purpose: the ranking reads the title and the 1,500-character excerpt, never the full text; only the page of results is joined to the files; the facets come from one narrow pass. Database tests (`LANKA_TEST_DATABASE_URL`): `pg_excerpts` (kinds, safety net, excerpts, purge, places, idempotency) and `docs_api::gazette_search_feeds_and_the_privacy_rule` (a name in the body of a land notice that is wrongly in the index finds nothing).

### 1.6 Weekly gazettes, Acts and Bills (migration 0026)

Three more collections in the same tables, listed from the same site (`documents.gov.lk`, read on 2026-12-04), through the same harvester, excerpts, mirror and prune. `lk-gazette-extraordinary` is untouched.

| Collection | Listing | Documents | Years | Ids |
|---|---|---|---|---|
| `lk-gazette-weekly` | `fetchDates` (all issue dates in one call) and one page per issue, `GET /web/Gazette?date=YYYY-MM-DD` | 1,067 issues (one a Friday; 36 in 2006, 44 in 2020), 5 to 8 sections each: about 6,000 documents | 2006-03-03 to today | `gzw-2026-11-27-s1`: issue date and the site's `sectionId` |
| `lk-acts` | `TableDataAction` of `/web/acts` (`act/get-all`), 200 a page, newest first | 1,741 (9 pages) | 1980 to today | `act-2026-28`: year, number padded to 2 |
| `lk-bills` | `TableDataAction` of `/web/bills` (`bill/get-all`) | 1,527 (8 pages) | 1988 to today (most from 2003) | `bill-2026-092`: year, number padded to 3 |

**Acts and bills** use the table the extraordinary gazettes use. The record has `actNo` / `actSubNo` (the year) / `actNoText` (`28/2026`) (`billNo*` for bills), the same description and keyword fields, `updatedAt` and `contents[]` (one file per language, `act-content/…`, `bill-content/…`). `number` is the number without padding (`92`), `sub_number` the year (`2026`); `pagination.page` and `limit` arrive as text. A search for `28/2026` returns that act (used to confirm a withdrawal). `--mode gaps` (consecutive gazette numbers) is for the extraordinary gazettes only and refuses the others. Their `harvest` settings say `idScheme: yearFirst`, `numberPad` and `kind`.

**The weekly gazette** is not a document with a number but a Friday issue made of PDFs per part and section and language. The unit is the section of an issue. `sectionId` is the site's own and stable: 1 Part I Section (I) General, 2 and 3 Section (IIA) and (IIB) Advertising, 4 Section (III) Trade marks and patent notices, 5 Part II Legal, 6 Part III Lands, 7 Part IV(A) Provincial Councils, 8 Part IV(B) Local Government (parts V Quarterly Book Statement and VI List of Jurors are listed empty on the dates read). A section has one PDF per language (the EPUB copies the site also lists are not archived; a second PDF of a language is ignored and counted). The title is generated (`Weekly Gazette of 27 November 2026 - Part I, Section (I): General`, English only; the web names a section in the reader's language from its date and id). `number` is null: the weekly issue number (`No. 2,517`) is printed in each PDF's heading and could be read from the text later. The issue pages are paced (`issueDelayMs`, 1 s); an incremental run re-reads the newest four issues (the press uploads sections over several days) and goes on until an issue has nothing new or changed; a sweep reads all of them and withdraws what is gone. A date that fails after the retries is skipped and counted, and a sweep then withdraws nothing.

**Privacy for the weekly gazette.** It prints many notices that name private people (probate and deceased estates, court and insolvency notices, change of name, licences, land, vacancies and exam results, tenders, company notices). The kind is fixed by the section when the harvester creates the row (`lanka_core::docs_search::weekly_section_kind`), so a title-only section is never indexed, even before `lanka docs excerpts` has run:

| Section | Kind | Body searchable | Why |
|---|---|---|---|
| Part I Section (I) General | `weekly_general` | yes | proclamations, appointments, government notifications, orders: public acts of government |
| Part IV(A) Provincial Councils | `weekly_provincial` | yes | governors' proclamations, provincial statutes and by-laws: public law |
| Part IV(B) Local Government | `weekly_local` | no | by-laws and budgets sit with tenders, vacancies, results of examinations and revenue notices that name people; flip it only after a sample review |
| Section (IIA), (IIB) Advertising | `weekly_advertising` | no | tenders, vacancies, auctions, lost documents, company notices |
| Section (III) Trade marks and patents | `weekly_trade_marks` | no | applicants |
| Part II Legal | `weekly_legal` | no | court, probate, insolvency, notaries |
| Part III Lands | `weekly_lands` | no | land notices |
| anything else (parts V and VI, a new `sectionId`) | `weekly_other` | no | starts closed |

Acts and bills are public law: `act` and `bill`, searchable by body. The four places of §1.5 hold for all of it: (1) `registry/docs/kinds.yaml` lists the kinds (`from_listing: true`, no patterns; the engine refuses a file that disagrees with the code's decision, and the body safety net and the title patterns never apply to them: an Act about land acquisition is an Act); (2) `index_text` and `lanka docs excerpts` never index or read a title-only section; (3) migration 0026 extends the check constraint `documents_private_kinds_title_only` to the new title-only kinds; (4) the search, the feeds and the single-document read gate on `body_searchable` as before. A weekly row without a kind falls back to `weekly_other`. Residual risk, stated: Section (I) and IV(A) may carry a notice that names a private person (a list of exam results, an honours list); the first-1,500-character safety net cannot see that deep. Read a sample of `weekly_general` excerpts of the backfill before announcing the weekly search, and flip a section to title-only by one line in `weekly_section_kind` (and the same line in `kinds.yaml`, the constraint and `TITLE_ONLY_KINDS`).

**Search.** `GET /v2/gazettes` (and the feeds, `meta`) take `type`: see §1.5. Items and the detail carry `type`; facets carry `type`; `restricted_in_scope` counts the title-only documents of the types searched. The page `/gazettes` has a type control (extraordinary by default, weekly, acts, bills, all), and a type badge in results and in the detail modal; a kind filter appears when the type has more than one kind.

**Acts and bills linked.** The detail of an Act lists the Bill it came from (`rel: "bill"`) and a Bill the Act it became (`rel: "act"`): the same English title without the Bills' mark (`- GS`, `- Bill`, `(Bill)`), the bill dated on or before the act and at most two years before it, the nearest one. A heuristic on titles (a title that comes back every year links the nearest earlier bill), computed on read, and the page says "matched by title and date". Not done, and future: the weekly gazette that publishes an Act's certificate (matching by title and year in Part I Section (I) text) and amendments between acts.

**GitHub.** One public repository per collection (13 §1.4: `metadata/` is per collection, so collections do not share one): `lanka-data-layer/archive-gazettes-weekly`, `lanka-data-layer/archive-acts`, `lanka-data-layer/archive-bills`, named like ADR 0027's `archive-<collection>`. Assets keep `<doc_id>_<lang>.pdf` and the releases keep the monthly `gazettes-YYYY-MM-<lang>` tags (a cosmetic prefix in the acts and bills repositories; acts and bills are sparse, so a year-sized release would suit them better and is a follow-up). The daily job runs the extra collections named by `LANKA_ARCHIVE_EXTRA` (`collection=owner/name,…`) after the primary one, each to its own repository and clone; one failing does not stop the others. **No repository is created by the code.** Volume of a full backfill (from listing counts and 12 sampled PDFs, 2026-12-04): about 16,000 files and 8 to 16 GB for the weekly gazette (5 to 8 sections a week, three languages; Section (III) PDFs reach 4 MB, most are 0.05 to 0.6 MB), 4,200 files and about 1 GB for the acts, 4,300 files and under 1 GB for the bills (about 24,500 files and 10 to 18 GB in all); text about 10 % of that. The weekly listing is 1,068 requests; the acts and bills 17 requests; every file is one request through the pacing the mirror and the file downloader already keep.

## 2. The state over time (track C)

This track gets its own schema, `civic`. It follows OpenGIN's essence: every fact has a validity interval. It differs in three ways: it is relational, it is bitemporal, and every fact carries evidence.

```sql
civic.entities (id text pk, kind text,   -- ministry | department | statutory_body | office | person | local_authority | court
                name jsonb, pcode text,  -- the place the entity governs or sits in, when it has one (district secretariat → adm2)
                valid_from date, valid_to date, recorded_at timestamptz)
civic.relations (subject text, predicate text, object text,  -- department under ministry, person holds office, ministry has function
                 valid_from date, valid_to date,
                 evidence_doc text references docs.documents, evidence_page int, evidence_quote text,
                 recorded_at timestamptz, superseded_at timestamptz)   -- correcting a fact supersedes it, never deletes it
civic.functions (id, entity, text jsonb, valid_from, valid_to, evidence_doc ...)  -- "subjects and functions" lines
```

Sources, in order of use:

1. The gazettes that assign subjects, functions and departments to ministries. These come after every cabinet change. Extraction is proposed by rules and LLM, then reviewed, using the existing review gate for class B.
2. Appointment gazettes: ministers, secretaries and heads of department.
3. Parliament members and cabinet decisions (registered sources `parliament-lk` and `nuuuwan-lk-cabinet-decisions`).

Queries this answers: who held this portfolio on a date, which ministry a department sat under over time (a flow view), and which bodies govern a given p-code.

### 2.1 Build C1: ministries and their institutions over time (binding contract)

**Instruments.** Under Article 44(1) of the Constitution, the President notifies by gazette the Cabinet ministers, their subjects and functions, and the departments, statutory institutions and public corporations in each minister's charge. A **baseline** sets out the whole schedule. Its notification reads "…the subjects and functions and Departments… shall be as set out in the schedule…". Its notification says the President has "determined the number of Ministers". Examples are 1651/20 (2010), 1896/28 and 1897/15 (January 2015; 1897/15 "amends" 1896/28 by substituting the whole schedule, so it is a baseline), 1933/13 (2015), 2103/33 (2018), 2153/12 (2019), 2187/27 (2020), 2281/41 and 2289/43 (2022), and 2403/53 and 2412/08 (2024).

A **supplement** assigns subjects and functions only to the Ministers just appointed ("…to be assigned to the Ministers appointed under Article 43… have been determined…"), and says nothing about the number of ministers. The crisis gazettes of November 2018 are supplements: 2096/17 (19 ministers), 2096/25 (2) and 2096/68 (10) together form a cabinet of 31, like the baseline 2103/33 that follows. The structure in force is the latest baseline. A run of supplements after a baseline (or after another supplement) accumulates into a new structure that **replaces** the previous one from the first supplement's date. Each later supplement in the run adds or replaces headings by `portfolio_key`, from its own date. A later baseline starts afresh. The same accumulation serves the build, `structure` and `diff`.

An **amendment** amends a named baseline "with effect from" a date. It does so heading by heading and column by column: insert an item after item N, omit item N, substitute item N, or renumber N–M. 2458/65 (2025), which amends 2412/08, is an example.

Each baseline's or supplement's schedule repeats one block per minister (the **table layout**, 2010–2019 and 2022–2025):
- a heading, `NN. Minister of …` (also `(N) Minister of …`, `NN Minister…`, and `Ministry of …` in 2010), followed by `(Contd.)` on continuation pages. A new minister can start in the middle of a page, with or without a repeated column header;
- three columns: Column I, *Subjects and Functions*, as a numbered list; Column II, *Departments, Statutory Institutions and Public Corporations*, as a numbered list; Column III, *Laws, Acts and Ordinances to be Implemented*, one per act (with bullets on some pages, with hanging indents or only act names on others).

2187/27 (2020) has a second, narrative **policy-statement layout**: `N.0 Minister of …` sections, each with the parts *Purview*, *Subjects and Functions*, *Special Priorities* and *Related Institutional and Legal Framework*, followed by `N.k State Minister of …` sections. It is read into the same model: the Cabinet minister's numbered *Subjects and Functions* are the functions; the institutions of the framework tables of the Cabinet minister and then of his State Ministers (whose institutions are in the ministry's charge) are the institutions, numbered 1..n in reading order (groups such as `1. Treasury Affairs` with roman-numbered institutions are labels, not institutions); the bullets of the right band are the laws. State Ministers' own functions are left out.

**C1 scope:**
- Baselines are parsed fully.
- Amendments are recorded as timeline events, with the baseline they amend and their effective date.
- Applying amendment operations is C2 (§2.2), and goes through review.

**Schema** (migration `0018_civic.sql`, schema `civic`, owner `lanka_owner`; `lanka_ingest` writes and `lanka_api` reads, with grants by `civic.apply_grants()`):

```sql
civic.instruments (doc_id text pk references docs.documents, kind text check (kind in ('baseline','supplement','amendment')),
  effective_from date not null, amends text references civic.instruments,   -- the baseline or supplement an amendment amends
  head_of_state text, parser text not null, parsed_at timestamptz,
  status text not null check (status in ('validated','needs_review','approved','rejected')),
  checks jsonb not null default '[]')          -- [{check, ok, detail}] from validation, shown to reviewers
civic.portfolios (doc_id text references civic.instruments, seq int,   -- the heading number, "01"
  title text not null,                       -- "Minister of Defence"
  portfolio_key text not null,               -- slug of the title without "Minister of": "defence"
  first_page int, primary key (doc_id, seq))
civic.items (doc_id text, seq int, col text check (col in ('function','institution','law')), item_no int,
  text text not null, entity_key text,       -- set for institutions
  page int, primary key (doc_id, seq, col, item_no), foreign key (doc_id, seq) references civic.portfolios)
civic.entities (entity_key text pk, name text not null, kind text not null
  check (kind in ('department','statutory_body','corporation','company','fund','university','force','other')),
  aliases text[] not null default '{}')
civic.assignments (entity_key text references civic.entities, doc_id text references civic.instruments, seq int,
  portfolio_title text, portfolio_key text, valid_from date not null, valid_to date,   -- null = still in force
  page int, primary key (entity_key, valid_from))
```

**Entity keys.** An entity key is the institution's name lower-cased, with these changes:
- `&` becomes `and`;
- "Ltd", "Ltd." and "(Pvt)" become `limited`;
- a leading "the" is dropped;
- punctuation and extra spaces are removed;
- the result is slugged.

`registry/civic/aliases.yaml` maps renamed or reworded institutions to one key, for example `{ "sri lanka telecom regulatory commission": "telecommunications-regulatory-commission-of-sri-lanka" }`, and is reviewed like any registry change. A hyphen between two letters (`Ter-minal`, `Non- Governmental`, set by a line wrap) and zero-width characters never change a key. In an alias file, a lower-case slug is taken as a key and anything else as a name. The entity's name is its latest wording that has no wrap hyphen; its other wordings are its `aliases`. Kind is guessed from the name: Department…, …Authority/Board/Commission/Council → `statutory_body`, …Corporation → `corporation`, …Limited/PLC → `company`, …Fund → `fund`, University… → `university`, Sri Lanka Army/Navy/Air Force/Police → `force`.

**Parser** (`lanka-ingest/src/civic/`). The parser reads the English PDF's words with their boxes, through extractd, either `pdf_words` or the local `pdftotext -bbox-layout`. On each page:
- the x positions of the "Column I/II/III" header words split the page into three bands;
- a minister heading is a line matching `^\(?\d{1,3}[.)]?\s*Minist(er|ry) of` next to a column header. A new heading must be numbered like the minister in progress (a `(Contd.)` heading) or the next one, and be followed by item 1, so an item such as `2. Minister of X to be consulted` stays an item. A header printed out of place on one page is replaced by the bands of the page before;
- items are numbered lines. Wrapped lines join until the next number (a number printed with a typo, such as `3l.`, `15,` or `23,.`, is read when it is the next one expected). A line back at the number's edge under hanging text is a note and stays out of the item. A line ending in `-` before a lower-case letter is a word split by the line break and joins without the hyphen (`Authori-` `ty`); before a capital the hyphen is real and stays, with no space. This holds in all three columns. Column III items start at a bullet when the page has bullets, otherwise at the left edge when the page indents wrapped lines, otherwise after a line that completes an act name, a pattern of the form `… Act No. N of YYYY`, `(Chapter N)` or `Ordinance`.
- the 2020 layout is read by `schedule_b` when the table parser finds nothing (see above).

**Validation**, stored in `checks` (`[{check, ok, detail}]`):
- `schedule_found`: at least one table or policy-statement section with a minister's heading was read;
- `headings_sequential`: heading numbers run 1..n with no gap;
- `items_sequential`: inside each heading, Column I and Column II numbers run 1..k with no gap;
- `institution_text_clean`: no institution's text holds an act citation (`No. 37`, `of 1991`, `… Act,`, `Ordinance`, a trailing number) or ends by repeating a word already in the name: both mean words of a neighbouring column were glued on. A list of two things (`… and …`, commas, parentheses) may repeat a word;
- `headings_have_items`: every heading has at least one item;
- `heading_count`: the heading count matches the count of distinct minister headings found in the plain text (a heading's number and words that the PDF's text flow splits across lines still count);
- for a supplement, `run_coverage`: the supplements of its run up to and including it cover at least 30% of the ministers of the baseline before the run;
- for an amendment, `amended_baseline`: the gazette it names is an extracted baseline or supplement (a named amendment resolves to the baseline it amends);
- `parser_warnings` (information only): what the parser set aside, such as an unnumbered note ("Institution being reviewed") or a header printed out of place.

All checks passing → `validated`; otherwise `needs_review`. A reviewer can `approve` or `reject` (recorded in `checks`). The API serves `validated` and `approved` instruments only.

**Exceptions.** If a gazette really skips a number, no parser can fix it. `registry/civic/exceptions.yaml` lists, per `doc_id`, `expected_gaps: [{heading, column: I|II, missing: [N], note}]`, each checked against the PDF page by a reviewer. `items_sequential` then passes, with the exceptions quoted in its `detail`. `expected_citations: [{heading, item_no, note}]` likewise lets an institution whose real name cites an act pass `institution_text_clean` (2153/12, heading 28 item 1). Today: 1651/20 (heading 02 Column II prints 42 then 44; heading 43 Column II prints 5 then 7) and 1933/13 (heading 38 Column I prints 4 then 6).

**Build** (`lanka civic build`). Take the validated or approved baselines and supplements and compose them into structures (see Instruments): a baseline, or a run of supplements accumulated. Structure *i* holds from its own date (the date of its latest gazette) until structure *i+1*'s date, or until now for the last one. Its institutions become `assignments` with that interval, and an entity in consecutive structures under the same `portfolio_key` keeps one continuous row; the row's `doc_id`, `seq` and `page` are those of the gazette that first listed it there. An institution listed under two ministers in one structure keeps its first listing. The build is idempotent and replaces `civic.assignments` and `civic.entities` in one transaction.

**CLI:**
- `lanka civic aliases suggest [--min 0.85]` compares every pair of entity keys (pg_trgm similarity of the de-slugged names), skips pairs that already resolve to one key or that `aliases.yaml` already joins, and writes the candidates, most similar first, to `registry/civic/alias-suggestions.yaml` (`{a, b, similarity, seen_in: [gazette numbers]}`). It is a review aid: nothing is ever applied automatically;
- `lanka civic discover` lists candidate instruments from `docs.documents` titles and text.
- `lanka civic extract <doc_id>|--all` parses and validates.
- `lanka civic approve|reject <doc_id> --by <handle>`.
- `lanka civic build` rebuilds `civic.assignments`.
- `lanka civic show --at YYYY-MM-DD` prints the structure in force on that date.

**API** (read-only, `lanka_api`). Responses follow ADR 0030 (`{data, meta, links}`, problem documents with a stable `code`). Every list below and in §2.3–2.4 (`instruments`, `entities`, `presidents`, `eras`, `offices/counts`, `tenures?office=|person=`, `portfolio-families`) is a cursor-paged collection: `limit` + `cursor` in, `meta.page` + `links.next` out, the ETag a hash of the body. `entities` takes `limit` 1–500 (default 50, `meta.page.total` null); `offices/counts` 1–5,000 (default 2,000); the others 1–1,000 (default 500, `meta.page.total` = the list's length), so every current list fits in one page. `tenures?family=` is one resource and takes no `limit`/`cursor` (400 `invalid_query`). A date before the first parsed schedule is 404 `not_in_coverage` with `earliest`; a malformed date names its parameter (400 `invalid_parameter`), a missing `from` of `diff` is 400 `missing_parameter`.

| Endpoint | Returns |
|---|---|
| `GET /v2/civic/instruments` | `[{doc_id, kind, effective_from, amends, head_of_state, status, portfolios, institutions, title, number}]`, newest first, every instrument of every kind and status (including `needs_review`; `portfolios` and `institutions` are 0 when unparsed), `number` as `"2412/08"`, `title` the English title of the document, for the timeline |
| `GET /v2/civic/structure?at=YYYY-MM-DD` | `{at, instrument:{doc_id, effective_from, number}, composed_of:[{doc_id, effective_from, kind}], amendments_since:[{doc_id, effective_from, title}], portfolios:[{doc_id, seq, title, short_title, portfolio_key, page, functions:[{item_no, text}], institutions:[{item_no, text, entity_key, kind, doc_id, page}], laws:[{item_no, text}]}]}`. Since C2, `composed_of` ends with the amendments applied, an institution's `doc_id` is the gazette its line is printed in, and `amendments_since` lists only the amendments in force by `at` that are not applied (§2.2). Without `at`, today. `instrument` is the latest gazette of the structure; `composed_of` lists the gazettes it is made of (one baseline, or the run of supplements); each portfolio carries the `doc_id` it is printed in, which its pages refer to. `title` is as printed (`Minister of Defence`), `short_title` has the `Minister of`/`Minister for` prefix dropped (`Defence`). For a date before the first parsed schedule: 404 with `payload.problem = {code: "not_in_coverage", earliest: "YYYY-MM-DD"}`. |
| `GET /v2/civic/diff?from=DATE&to=DATE` | `{from:{doc_id, effective_from}, to:{…}, moved:[{entity_key, name, kind, from:{portfolio_key, title, short_title, page}, to:{…}}], added:[{entity_key, name, kind, to:{…}}], removed:[{entity_key, name, kind, from:{…}}], portfolios:{added:[title], removed:[title], kept:[{from_title, to_title, from_key, to_key, overlap, renamed}]}, counts:{moved, added, removed, portfolios_added, portfolios_removed, portfolios_renamed}}`. Both dates use the composed structure. `page` is the institution's page in that side's gazette. 404 as for `structure`. |
| `GET /v2/civic/entities?q=&limit=&cursor=` | `[{entity_key, name, kind, current:{portfolio_title} or null}]` |
| `GET /v2/civic/entities/{key}` | `{entity_key, name, kind, aliases, history:[{portfolio_title, portfolio_key, valid_from, valid_to, doc_id, page}]}` |
| `GET /v2/documents/{doc_id}` | `{doc_id, number, issued_on, title, files:[{lang, status, pages, bytes, sha256}], source_url}` (from 1.3) |
| `GET /v2/documents/{doc_id}/{lang}.pdf` | The archived blob, `application/pdf`, with a `Link: <source_url>; rel="via"` header. The web links to it with `#page=N`. |

**Renamed ministries in `diff`.** Two ministries (one from each side) are the same ministry, `kept`, when they have the same `portfolio_key`, or their institutions overlap: Jaccard at least 0.5, or the new one keeps at least 60% of the old one's institutions. `overlap` is the Jaccard value and `renamed` is true when the keys differ. One ministry can pair with several (two merged into one). An institution counts as `moved` only when its old and new ministries are not a kept pair; `portfolios.added` and `removed` are the ministries with no pair.

**View** (`/government` in web-v2):
- **Timeline.** Every instrument on one axis, with baselines as tall marks and amendments as small marks, banded by head of state. The selected date drives everything below it.
- **Structure at a date.** One card per ministry, showing its institution count and kind chips, with institutions listed and functions folded. A search box highlights an institution wherever it is.
- **Compare.** Pick two dates; the default is the previous baseline against the current one. Counts sit at the top: moved, added, removed, ministries added and removed. A flow diagram has old ministries on the left and new on the right, with a ribbon for each group of institutions that moved. Lists follow.
- **Institution history.** A drawer with one bar per assignment over time, coloured by ministry.
- **Evidence.** Every item and assignment links to the gazette PDF at its page.

### 2.2 Build C2: amendments applied (binding contract)

**Reading** (`lanka-ingest/src/civic/amend.rs`, pure). An amending schedule is read clause by clause from the PDF's words, in reading order, after the word `SCHEDULE`. Running heads, page labels and print codes are dropped. A clause `(N)` names a heading:
- `With reference to the Heading, No. "02. Minister of …"`;
- `Heading (1) Minister of …`;
- `Heading : Minister of … (No. 4)`;
- `heading, ''Minister of … (No. 31)''`.

Its lettered sub-clauses `(a)`… (or one unlettered `By omission …` line) each make one change. The changes read:

| op | printed as |
|---|---|
| `omit` | `by omitting item(s) N, M to K`, or the items printed below (numbered, or acts after a bullet), or quoted in the sentence |
| `insert` | `insertion/addition of the following item(s) immediately after item N` (or `before item N`, or after a quoted act in Column III, or at the end) |
| `substitute` | `substitution of following item instead of item N`; `omitting item N and insertion of the following item`; `item N as -`; `instead of items 6, 10 and 13 respectively` (one per item) |
| `renumber` | `re-numbering of items 56 to 62 respectively, as numbers 57 to 63` (groups joined by `and`); `re-numbering the items 21 and 22` (numbered on from the item before); `re-numbering the items from 22` (that item and every one after it) |
| `replace_column` | `in Column I change as follows` |
| `replace_columns` | `by omission of the items in Columns I, II and III thereof and insertion of the following items` (a table without a heading) |
| `rename_heading` | `The Heading (thereof) as "…"` |
| `insert_heading` | `By insertion/addition of the following new Heading(s) after … the Heading …`, then the tables |
| `replace_heading` | `By the omission of the said Heading … and the insertion of the following Heading`; `By the substitution for the Heading …`; a schedule made only of heading tables replaces those headings |
| `omit_heading` | `By the omission/removal of the (said) Heading …` |
| `renumber_headings` | kept as a record; headings are found by title |
| `unparsed` | anything else, with the reason, so nothing is ever dropped |

Tables are read by the C1 table parser on the words of the table alone, cut where the next clause starts. A change made `(only in Sinhala/Tamil Notification)` is read, stored with `lang_only`, and not applied to the English schedule. Extract stores the changes in `civic.amendment_changes` (migration `0019`) and adds the check `changes_read`, which fails when any change is `unparsed` or none was read.

**Applying** (`apply.rs`, pure; `consolidate.rs`, the first step of `lanka civic build`). The timeline is replayed in date order. Baselines and runs of supplements compose as in §2.1. Each amendment is applied to the structure in force just before it:
- **Headings** are found by portfolio key, then by a close title (word overlap ≥ 0.8, or ≥ 0.4 when the printed number agrees; a close match always goes to review). A clause's heading is found once, so a clause that renames its heading first still changes its columns.
- **Items** are found by the numbers they had before the clause, so `insert 56 after 55` then `renumber 56–62 as 57–63` moves the old items. When a change prints both a number and the text, both must agree; if they disagree, the text decides only when it names exactly one item, and the change goes to review. Column III items are found by their text (word overlap ≥ 0.6).
- A change that cannot be placed is **skipped, never guessed**.
- An omission leaves a gap in the numbers; the amended columns must still number upwards.

Checks stored on the amendment (`changes_read` from extract, the rest from the build):
- `amended_structure`: the gazette it names is part of the structure in force;
- `changes_applied`: every change applied as printed (changes in the Sinhala or Tamil text only do not count against it; no changes at all fail it);
- `numbering_consistent`: the columns it changed still number upwards;
- `earlier_amendments_served`: every earlier amendment of the same structure is served.

Status follows the checks unless a reviewer approved or rejected the amendment. An amendment is **served** when it is validated or approved and every earlier amendment of its structure is served. An amendment that is not served, but not rejected, is still the base for later amendments, so their own changes resolve; they wait with it. A rejected amendment is skipped.

**Storage.** The structure as amended is written under the amendment's `doc_id` in `civic.portfolios` and `civic.items`, one heading per position, and every heading and line keeps `source_doc`, the gazette it is printed in. A served amendment is a step of the timeline: it replaces the structure from its date, its `composed_of` is the structure it amends plus itself, and it does not end a run of supplements. Assignments then read amended structures like any other, so an institution added by an amendment starts on the amendment's date, with the amendment's page as evidence. `civic.amendment_changes` records, per change, `applied`, `ok` and a plain `note`.

**Read side.**
- `GET /v2/civic/instruments/{doc_id}/changes` → `{doc_id, number, effective_from, amends, status, checks:[{check, ok, detail}], changes:[{change_no, clause, heading_no, heading_title, op, col, lang_only, page, text, applied, ok, note}]}`.
- `GET /v2/civic/instruments` adds `changes` and `changes_applied`.
- `lanka civic changes <doc_id> [--problems]` prints the same for review.
- `lanka civic discover` also lists titles that amend an extracted schedule by number ("Amended Gazette Extraordinary No. 2289/43 …"), which need not say "duties" or "functions".

**View.** The timeline fills an applied amendment's mark and outlines one that is not applied. The structure says "as amended N times" and lists the amendments applied, and those in force but not applied, each with a **What changed** drawer: the changes grouped by ministry, in plain words, each with its page, whether it applied, and why not. For a served amendment, the drawer also offers the comparison of the day before with its date.

**Known limits** (2026-11-24, local run over the archive):
- 76 amendments since 2011; 9 applied and served.
- The 2020 policy-statement layout (2187/27 and its 17 amendments, which replace whole sections, and the reprints 2194/74 and 2196/27) is not read yet (C2b).
- The 2011–2014 amendments name 1681/03 (November 2010), which the document listing does not hold.
- The "English" file of 2303/17 is the Tamil text, so the 2289/43 chain waits at 2311/42.
- 2458/65 (2025) applies 71 of 83 changes cleanly; its three problems are errors in the gazette itself (an act "No. 07 of 2070", an act omitted from a heading that does not list it, and an inserted item 4 that leaves the old item 4 unrenumbered). It waits for review.

### 2.3 Build C3: persons, offices, tenures (binding contract)

Phase 1 of the civic data plan: **presidents and prime ministers since 1978, with faces**. Ministers, parliaments, seats and elections follow in later builds under the same tables. The question it answers is "who was in charge, and when?", and it replaces the president bands that web-v2 hard-coded.

**Principles.**
- Evidence or review. A term that starts on or after 2010-01-01 carries the gazette that prints it (`evidence_doc`, `evidence_page`, `evidence_quote`) or is `needs_review`. Earlier terms come from a hand-reviewed seed, `source = 'seed'`, `status = 'needs_review'`, and are served with `verified: false`: the archive starts in 2010, so no gazette exists to check them against.
- Contested is not fact. A tenure the courts later undid (October to December 2018) has `ended_by = 'annulled'`, `contested = true` and an `evidence_url` to the judgment; it is shown, marked.
- Names are resolved once, at build time, through `registry/civic/persons.yaml`. Nothing joins on a name at read time, and a name that matches two people is never guessed.
- Public-office facts only: a name, how it is printed, a Wikidata id. No date of birth, address, family or religion.

**Schema** (migration `0020_civic_offices.sql`; same owner and grants as §2.1, through `civic.apply_grants()`):

```sql
civic.persons (person_key text pk,        -- 'ranil-wickremesinghe'
  name text, short_name text,             -- 'G. Rajapaksa': tells namesakes apart
  name_si text, name_ta text,             -- native-reviewed only, never machine-translated
  aliases text[], wikidata_qid text, recorded_at timestamptz)
civic.person_media (person_key, role check (role in ('portrait')),   -- pk (person_key, role)
  sha256 text,                            -- the original, store raw/<sha>
  derivatives jsonb,                      -- {"96": "<sha>", "256": "<sha>"}: square WebP, also store raw/<sha>
  width int, height int,                  -- of the original
  source_url text,                        -- the Commons file page
  licence text check (licence ~ '^(PD|CC0|CC-BY-[0-9.]+|CC-BY-SA-[0-9.]+|GODL-India)$'),
  licence_url text, artist text, credit text, taken_on date,
  crop jsonb,                             -- [x, y, w, h] of the square kept, in pixels of the original
  verified_at timestamptz,                -- the licence was read from Commons on this date
  -- 0033: a second rights class (see "Official photos" below)
  rights_class text check (rights_class in ('free_licence','official_all_rights_reserved')),
  publisher text, original_url text, rights_statement text, rights_basis text)
  -- person_media_rights_check: free_licence = the allow-list above and a licence_url;
  -- official_all_rights_reserved = licence 'All-rights-reserved', no licence_url, publisher, statement, basis
civic.media_switches (rights_class text pk, shown boolean, set_at timestamptz, note text)
  -- no row or shown = false hides the class; official photos are hidden unless a row shows them
civic.offices (office_key text pk,        -- 'president', 'prime-minister' (later 'minister:<portfolio_key>', ...)
  kind text, title text, portfolio_key text, pcode text, rank int)
civic.tenures (office_key, person_key, valid_from date, valid_to date,   -- null = in office; pk (office_key, person_key, valid_from)
  basis text check (basis in ('elected','appointed','acting','elected_by_parliament','succession')),
  ended_by text check (ended_by in ('term_end','resigned','removed','dissolved','died','replaced','restructured','annulled')),
  title_printed text, ed_code text, party text,
  election text,                          -- the election that began the term ('pres-2019'), when there was one
  evidence_doc text references docs.documents, evidence_page int, evidence_quote text,
  end_evidence_doc text references docs.documents, end_evidence_page int, end_evidence_quote text,
  see_also text[],                        -- gazettes that bear on the term without being its evidence
  evidence_url text,                      -- an official non-gazette source (a judgment), only when no document exists
  contested boolean, note text,
  source text check (source in ('gazette','seed','registry')),
  status text check (status in ('validated','needs_review','approved','rejected')),
  checks jsonb, recorded_at timestamptz, superseded_at timestamptz)
civic.eras (era_id text pk,               -- 'era-2022-07-22'
  valid_from date, valid_to date, president text, prime_minister text,   -- person keys
  parliament_no int,                      -- null until the parliaments build
  structure_doc text references docs.documents)
civic.instruments.head_of_state_key text references civic.persons          -- additive
```

`civic.parliaments` and `civic.seats` of the data plan are not part of C3 Phase 1; they come with the parliaments build. Ministers are §2.4.

**Registry** (reviewed like `aliases.yaml`; the files document their own fields):
- `registry/civic/persons.yaml`: `{person_key, name, short_name, wikidata, aliases[]}`. A name or alias belongs to one person.
- `registry/civic/terms-seed.yaml`: `terms: [{office, person, from, to, basis, ended_by, party, election, evidence, end_evidence, see_also, evidence_url, contested, note}]`. `evidence` is `seed`, or `{doc, page, quote}`. It is the only place pre-2010 facts come from. Wikidata is used once to draft it, then it is corrected by hand and never synced. A person re-appointed after a dissolution is two rows, so each carries its own gazette. Terms of one office never overlap.
- `registry/civic/portraits.yaml`: `official_portraits: shown | withdrawn` (the switch, below), then `{person_key, commons_file, crop: [x,y,w,h], note}`, `{person_key, parliament_member_id, crop, note}` or `{person_key, skip}`: a curator's pin per person, exactly one source each. Never Wikidata P18 taken blindly. A Commons file is preferred whenever one exists. Every portrait is cut to the same shape, a square (default: the largest square at the top centre of a portrait-shaped Commons photo, the centre of a landscape one; a passport-style official photo is kept whole, centred on a square of its height filled with its own background, so it shows the head and shoulders), and served at 96 and 256 px.
- `registry/civic/parliament-members.yaml`: written by `lanka civic portraits parliament-review`, a record of how the members of the current Parliament on parliament.lk matched our people (`matched`, `review`, `no_person`); not an input.

**Seed** (`lanka civic seed`, `lanka-ingest/src/civic/persons.rs`). Idempotent; one transaction replaces the `seed` and `gazette` tenures of the two offices.
1. Read and check the registry without a database: unique keys and names, known persons, valid enums, `to` after `from`, `ended_by` iff `to`, no overlap inside an office, crops square.
2. For each piece of gazette evidence, read the page of the archived English text and look for the quote (case and whitespace ignored). Check `start_quote_found` / `end_quote_found`: found → `validated`, `source = 'gazette'`; not found, or the gazette not archived → `needs_review` with the failure in `checks`. `seed` evidence, and a term from 2010 on without a gazette, add `verified_against_gazette` and `gazette_required` as failed checks.
3. Derive `civic.eras`: boundaries are the tenure dates of president and prime minister and the dates the structure in force changes (the served structures of §2.1, amendments included); consecutive intervals with the same president, prime minister and structure merge, so a re-appointment on the day a tenure ends does not start an era. `lanka civic build` re-derives them, because the structure changes with it.
4. Set `civic.instruments.head_of_state_key` by comparing the printed signature (honorifics, case and punctuation ignored) with the names and aliases of `persons.yaml`. No match or no name leaves it null; a person who was not president on the instrument's date is reported as a warning.

**Portraits** (`lanka civic portraits fetch [--only KEY]`, `portraits.rs`). Per pin: the Commons API (`imageinfo` with `extmetadata`) gives the licence, artist, credit, date, size and original URL. The **allow-list** is public domain, CC0, CC BY-*, CC BY-SA-* and GODL-India, with an artist and a licence URL. NC, ND, fair use (`NonFree`), a missing licence or a missing artist reject the file: the person stays on initials, and a portrait stored earlier under a licence that no longer passes is removed. The original is stored content-addressed in `raw/`, cut to the square, scaled with Lanczos to 96 and 256 px and encoded as WebP, stored in `raw/` too; `verified_at` records the day the licence was read. The WebP is lossless: the pure-Rust encoder (`image-webp`) has no lossy mode, and lossy would need the C library libwebp. A portrait whose square is smaller than 256 px is reported as low resolution. A pin whose person is not in `civic.persons` (a database restored from a snapshot older than `portraits.yaml`) is reported as `no-person` without a download; it fails the run unless `--allow-partial`, which stores the others and exits 0 with a warning and the count (07 §9.13).

**Official photos** (`parliament_member_id`, added 2026-12). The official member photos the Parliament of Sri Lanka publishes on parliament.lk (`/uploads/images/members/profile_images/thumbs/{id}.jpg`, the largest size the site has; the member page shows the same file). The site says "Copyright © The Parliament of Sri Lanka. All Rights Reserved." and states no reuse licence. The project owner decided to use them for current office holders; they are recorded as exactly that and never as public domain or CC: `rights_class = 'official_all_rights_reserved'`, `licence = 'All-rights-reserved'`, `licence_url` null, `publisher = 'Parliament of Sri Lanka (parliament.lk)'`, `artist = 'Parliament of Sri Lanka'`, `credit = 'Photo: Parliament of Sri Lanka'`, `rights_statement = '© Parliament of Sri Lanka, all rights reserved; no reuse licence stated'`, `rights_basis` = official portrait of a public office holder, used by the owner's decision; `source_url` is the member's page and `original_url` the photo. The Commons allow-list is unchanged and never sees these files. A fetch reuses an original already stored from the same URL (`--refresh` downloads again), one request at a time.
- **The switch.** `official_portraits` in `portraits.yaml` is written to `civic.media_switches` by `lanka civic portraits switch` (no download) and at the start of every `fetch`. While it is `withdrawn`, every read (`portrait` objects, the image endpoint) leaves official photos out, the web shows initials, a fetch downloads none, and nothing is deleted; `shown` brings them back at once. A missing key, or no switch row in the database, means withdrawn. Official images are served with `Cache-Control: public, max-age=86400` so that cached copies of a withdrawn photo expire within a day.
- **Matching** (`lanka civic portraits parliament-review [--apply]`, `parliament.rs`). Reads robots.txt (and refuses a disallowed path), then the directory (`/en/members-of-parliament/mp-listing`, 64 per page, a second apart, cached for a day). Each member is matched to a person of `persons.yaml` or an approved suggestion only when the directory's office line names an office the person holds today in our record (same rank, the same ministry words) and every word of the printed name is in the person's name; or the printed name is exactly one person's name or alias and fits nobody else's; or it matches one person by surname and a full given name and that person holds no office the directory does not print. Everything else with a candidate goes to `review`; members with no candidate are `no_person` and, with `--apply`, become `pending` entries of `person-suggestions.yaml`. `--apply` pins the confident matches in `portraits.yaml`, replacing a `skip` and never a Commons file. Party and district are printed for the reviewer; we hold neither per person, so they decide nothing.

**API** (read-only, `lanka_api`; the envelope, ETag and `meta` as in §2.1). `meta.source` lists the gazette collection, `civic-seed` when a seed term is in the response, and one `commons:<file>` source per Commons portrait with its licence and attribution, or one `parliament:member-<id>` source per official photo with licence `All-rights-reserved` and the rights statement; `meta.licences` carries each licence with the artists, and `All-rights-reserved` with status `restricted`.

| Endpoint | Returns |
|---|---|
| `GET /v2/civic/presidents` | `[{person_key, name, short_name, from, to, basis, ended_by, party, election, contested, evidence:{doc_id, number, page, quote} or null, end_evidence, evidence_url, verified, note, portrait:{src_96, src_256, width, height, alt, artist, licence, licence_url (null for an official photo), source_url, credit, taken_on, rights_class, publisher, rights_statement, rights_basis} or null, initials}]`, oldest first, from 1978, acting periods included as `basis = "acting"`. `verified` is true when a gazette confirms the term, false for the seed. `src_*` carry `?v=<hash>`, which changes with the photo. `portrait` null: show `initials`. |
| `GET /v2/civic/eras?from=&to=` | `[{era_id, from, to, president:{person_key, name, short_name} or null, prime_minister, parliament_no, structure:{doc_id, number} or null}]`, eras that end after `from` and start on or before `to`; 400 for a bad date or `from` after `to` |
| `GET /v2/civic/persons/{key}` | `{person_key, name, short_name, aliases, wikidata, wikidata_url, initials, portrait, tenures:[{office_key, title, from, to, basis, ended_by, party, election, contested, evidence, end_evidence, evidence_url, see_also, verified, note}], elections: []}`; 404 for an unknown key |
| `GET /v2/civic/persons/{key}/portrait/{96\|256}.webp` | The image, `image/webp`, `Cache-Control: public, max-age=31536000, immutable` (an official photo: `public, max-age=86400`), `ETag` of its hash, `Link: <Commons file page or parliament.lk member page>; rel="via"`, `X-Licence`, `X-Licence-Url` (not for an official photo), `X-Rights` (official photos), `X-Artist` (percent-encoded). 404 for an unknown person, a person with no portrait, an official photo while they are withdrawn, or any other file name: the web shows the initials. |
| `GET /v2/civic/instruments` | adds `head_of_state_key` to each row (additive) |

**Lineage** (`GET /v2/civic/lineage?from=&to=`, `lanka-core/src/civic.rs`). Feeds the ministry flow chart: one column per full list of ministries, ribbons for how institutions moved from one list to the next. Read-only, same envelope and ETag as above; `meta.next` links the newest column to `/v2/civic/structure?at=`.
- `columns: [{doc_id, effective_from, number, head_of_state_key, portfolios: [{portfolio_key, short_title, institutions}]}]`: one per `baseline` with status `validated` or `approved` (supplements and amendments are not full lists), oldest first, without the interim lists below. `institutions` is a count, each institution under the ministry that lists it first.
- `interim: [{doc_id, effective_from, number, head_of_state_key, days_in_force, portfolios}]`: full lists that the next full list replaced within 30 days of their `effective_from` (e.g. `1896/28`, 2015-01-10, replaced by `1897/15` eight days later). They are not columns; `days_in_force` is the days until the next full list, `portfolios` the count of ministries. Oldest first; the newest full list is never interim.
- `links: [{from_doc, from_key, to_doc, to_key, institutions, relation}]`, only between consecutive columns; an interim list is bridged, so the column before it links straight to the column after it. They reuse the matching of `civic.diff` (`civic_timeline::compare`): `same`, `renamed` and `successor` are its kept ministry pairs (same key; Jaccard overlap >= 0.5; or the new ministry holds >= 60% of the old one's institutions), and `moved` is a group of institutions that changed between two ministries that are not a kept pair. `institutions` counts the institutions carried along the ribbon (0 is possible for a `same` pair whose institutions all left). Institutions added or removed carry no ribbon.
- `from` and `to` (`YYYY-MM-DD`) keep the columns and interim lists whose `effective_from` lies in the range and the links between the kept columns; a bad date, or `from` after `to`, is a 400.
- The result is cached in memory per process, keyed by a cheap signal over `civic.instruments` (id, status, date, person, latest `parsed_at`) and the row counts of portfolios, items and entities, so `lanka civic build` and `seed` show without a restart.

**Known limits** (2026-12-03):
- Terms before 2010 are the seed and unverified. The prime-minister tenure of 2015-01-09 to 2015-08-21 has no evidence: the archived file of gze-1896-29 (the title lists the appointment) is a copy of gze-1896-28.
- A term's start or end date can differ from the gazette's date where the Constitution fixes it (Mahinda Rajapaksa's second term began on 2010-11-19, nine months after the gazetted election); the note says so.
- Instruments with no printed head of state (three in 2015 to 2022) stay unlinked.
- D. B. Wijetunga has no portrait: no suitable licensed photo was found on Commons.

### 2.4 Build C3, phase 2: ministers (binding contract)

Phase 2 of the civic data plan answers "who held each ministry, and when?" from the appointment, resignation and removal gazettes the archive already holds. It fills `civic.offices` and `civic.tenures` for the minister offices and puts a holder on each heading of the structure. Parliaments, MPs, Governors and ministry secretaries are later builds.

**Principles.**
- A holder is evidence or review. Every tenure carries the gazette, page and words it was read from (`evidence_*`), and the gazette that ended it (`end_evidence_*`). A row the software could not settle is `needs_review` and is served marked, never hidden and never upgraded.
- The structure is the key. A Cabinet office is `minister:<portfolio_key>`, the key of the heading in force on the effective date (or of the next structure within 30 days: appointments often come a few days before the Article 44 gazette). State, deputy and non-Cabinet ministers are `state-minister:<slug>`, `deputy-minister:<slug>`, `non-cabinet-minister:<slug>` (the slug of the printed subject): there is no structure to match them to.
- Names resolve once, at build time, through `persons.yaml` and the reviewed `person-suggestions.yaml`. A name that matches two people, or one person only by a single initial, is `ambiguous` and goes to review. The surname alone never matches.
- One holder per Cabinet office at a time, except acting. Nothing in the data overlaps.
- Contested is not fact. Tenures that began between 2018-10-26 and 2018-12-21, and the Cabinet that the dissolution of 2018-10-26 ended, have `contested = true` and a note: a court ruled on them later.
- Public-office facts only. A person record exists only for a person with at least one tenure; `GET /v2/civic/persons/{key}` is a 404 for anyone else.

**Schema** (migration `0023_civic_appointments.sql`, same owner and grants as §2.1):

```sql
civic.appointment_rows (doc_id, notice, seq,            -- pk; one row per name and office as printed
  act check in ('appoint','resign','remove','change','charge','dissolve'),
  rank check in ('cabinet_minister','non_cabinet_minister','state_minister','deputy_minister'), acting boolean,
  name_printed text, title_printed text, from_title text,   -- 'Hon.' and 'M.P.' dropped; from_title: a change of portfolio
  effective_date date, effective_printed boolean,           -- false: the gazette's own date was used
  page int, quote text, layout text,                        -- rows | columns | lines | change | charge | sentence
  person_key text references civic.persons, person_match text,   -- exact | spelling | president; null = not resolved
  person_candidates text[],                                       -- when ambiguous
  office_key text, portfolio_key text, office_match text,         -- exact | alias | fuzzy | next_structure | other
  structure_doc text, checks jsonb, status text, parsed_at timestamptz)
civic.portfolio_families (portfolio_key pk, family_key text, label text, first_seen date, last_seen date)
```

`civic.offices` and `civic.tenures` (§2.3) take the minister offices: `kind` is `cabinet_minister`, `non_cabinet_minister`, `state_minister` or `deputy_minister`; `basis` is `appointed`, `acting` or `succession` (a holder carried over a renamed ministry); `ended_by` is `resigned`, `removed`, `replaced`, `restructured` or `dissolved`.

**Registry.**
- `registry/civic/persons.yaml`: presidents and prime ministers (§2.3), unchanged.
- `registry/civic/person-suggestions.yaml`: written by `lanka civic persons suggest`, decided by a person: `approve` (a new person), `alias` (the same person as `alias_of`), `reject` (not a name, or not a public office holder), `pending`. Decisions are kept when the file is rewritten. Approved entries are loaded as persons at extract time.
- `registry/civic/offices.yaml`: `{title, portfolio, from, to, note}` maps a printed title that no heading matches to a `portfolio_key` (a misprint in a gazette, a title used before the Article 44 gazette named the ministry). Never map a title to a ministry that took over only part of it.

**The parser** (`lanka-ingest/src/civic/appoint.rs`, pure). A gazette holds notices, each from "It is hereby notified" to "By order of". A notice appoints, accepts a resignation, removes, changes a portfolio, says a ministry is in the President's charge, or (a proclamation) dissolves the Cabinet. The names and the offices are read as two ordered lists and paired by position: a printed table pairs them row by row, and a table the OCR read a column at a time still keeps its order. An office with nobody waiting is a second office of the name before it; a name with no office is reported (`notice_complete` fails). A "Date" column gives each row its own date. Text is read through the archive's read-through ([`discover::read_text`]), so text that lives only on GitHub is fetched.

**Matching** (`appoint_match.rs`, pure). Names: exact on a name or alias of the registry; otherwise the consonant skeleton of the surname (Wickremesinghe and Wickramasinghe agree) plus at least one full given name or two agreeing initials. Titles: the words of the title (`&` and `and`, `Co-operative` and `Cooperative`, plurals, apostrophes ignored) against the headings of the structure in force; the same words are exact, an overlap of at least 0.8 is `fuzzy` and is marked for review, the rest goes through `offices.yaml`.

**Build** (`appoint_build.rs`). Rows are read in date order, with the served structures and the prime ministers' tenures merged into the timeline.
1. An appointment opens a tenure and closes the one it replaces. A re-appointment of the holder changes nothing.
2. A resignation or a removal closes the holder's open tenure of that office (or, when the office key differs by a rename, the holder's one open tenure of the same rank whose words overlap at least 0.5). A resignation that closes nothing is listed under `ends_without_a_tenure` in the review.
3. A change of portfolio ends the old office and begins the new.
4. "In the President's charge": the President in office that day holds it; it ends with his term.
5. The Cabinet dissolved on 2018-10-26 (Gazette 2094/43A) ends every Cabinet tenure open that day (`dissolved`, contested).
6. A new Prime Minister, or the same one named again after a dissolution, ends the state, deputy and non-Cabinet tenures of the last government (`dissolved`; the evidence is the gazette naming the Prime Minister).
7. Each served structure is the next full list. A Cabinet tenure whose ministry is not in it ends there (`restructured`). When the kept-pair rule of `civic.diff` calls the ministry renamed, the holder is carried to the new heading from that date as `basis = succession`, `needs_review`, with the old appointment in `see_also`: no gazette names them under the new title. The carried tenure ends when a gazette names a holder (the same person or another).
8. A tenure is `validated` when every row behind it passed its checks and it is not carried over; otherwise `needs_review`.
Idempotent: the gazette tenures of the four minister office kinds are replaced in one transaction. `lanka civic seed` never touches them.

**Commands.**
- `lanka civic appointments extract [--all [--from DATE] | --doc DOC_ID]`: read, parse, match, store the rows (default `--from 2015-01-01`, the first served structure).
- `lanka civic appointments build`: tenures, offices and families.
- `lanka civic appointments review [--out FILE]`: YAML of what needs a person: `names_to_decide`, `titles_to_map`, `notices_not_paired`, `ends_without_a_tenure`, `tenures_to_check`.
- `lanka civic appointments coverage [--from DATE]`: per served structure date, the headings with a holder and evidence, how many are verified, and the headings with no holder.
- `lanka civic persons suggest`: write `person-suggestions.yaml`.

**API** (read-only; the envelope, ETag and `meta` as in §2.1; holders' portraits add their Commons attribution to `meta`).

| Endpoint | Returns |
|---|---|
| `GET /v2/civic/structure?at=` | each portfolio gains `holder_state`, `holder`, `other_holders[]`, `last_holder`, `deputies[]`, `state_ministers[]`, `non_cabinet_ministers[]`, `secretary` (always null: secretaries are not read yet) and `family_key`; the top level gains `holders_coverage {from, ministries, with_holder, needs_review}`. Additive. |
| `GET /v2/civic/offices?at=` | `{at, president, prime_minister, speaker (null), cabinet:[{office_key, title, short_title, portfolio_key, family_key, holder_state, holder, other_holders, last_holder, deputies, state_ministers, non_cabinet_ministers, secretary}], non_cabinet[], state_ministers[], deputy_ministers[], secretaries[], unmatched:{deputy_ministers, state_ministers, non_cabinet_ministers}, coverage, structure_doc}` |
| `GET /v2/civic/offices/counts?from=&to=` | `[{date, cabinet, non_cabinet, state, deputy}]`, people holding at least one office of the kind, one point where a number changes (acting left out); 400 for `from` after `to` |
| `GET /v2/civic/tenures?office=\|person=\|family=` | exactly one parameter (400 otherwise). A list of holders for an office or a person; for a `family`: `{family_key, label, periods:[{from, to, title_printed, portfolio_key, doc_id}], tenures:[Holder], gaps:[{from, to, days, office_kind}]}`, gaps of two days or more in the Cabinet lane. 404 for an unknown office, person or family. |
| `GET /v2/civic/portfolio-families` | `[{family_key, label, current, titles[], from, to}]`, current first |
| `GET /v2/civic/persons/{key}` | each tenure gains `office_kind`, `portfolio_key`, `family_key`, `title_printed`, `short_title`, `status`; the person gains `current[]` (offices held today) and `first_gazetted` |

A **Holder** is `{person_key, name, short_name, initials, portrait, office_key, office_kind, title_printed, from, to, basis, ended_by, evidence{doc_id, number, page, quote}, end_evidence, evidence_url, verified, status, contested, note}`. `verified` is false whenever the tenure is `needs_review`. A **holder_state** is one of:

| State | When |
|---|---|
| `known` | one non-acting tenure covers the date (or only an acting one) |
| `held_by_president` | the holder is the President in office that day |
| `multiple` | two or more non-acting tenures cover the date: the most recent is `holder`, the rest `other_holders` |
| `vacant` | the last holder resigned, was removed or the Cabinet was dissolved and no successor is gazetted: `last_holder` carries the end |
| `none_found` | no appointment gazette names the ministry on the date. Normal, not an error: appointment gazettes do not name every ministry (Gazette 2411/10 names 21 ministers for 24 ministries; Defence, Finance and Digital Economy are the President's). `holder` is null, never a guess |
| `not_covered` | the date is before the first appointment read (`holders_coverage.from`, 2015-01-12) |

A deputy, state or non-Cabinet minister is attached to a heading when the words of the office are all among the words of exactly one heading ("Deputy Minister of Housing" to "Urban Development, Construction and Housing"); with two such headings, or none, it is listed under `unmatched`. A `family_key` is the portfolio key of the earliest member of a chain of ministries that `civic.diff` calls the same or renamed between consecutive structures (never split or merged).

**Results** (local database, 2026-12-04). 478 gazettes read, 1,028 rows (834 validated); 706 tenures in 469 offices (593 validated, 113 `needs_review`, 108 contested); 226 portfolio keys in 146 families; no overlapping Cabinet tenures. `lanka civic appointments coverage` gives, for each served structure, the Cabinet headings that have a holder with a gazette as evidence:

| Structure | Headings | With holder | % | Within 30 days |
|---|---|---|---|---|
| 2015-01-10 (1896/28, in force 8 days) | 3 | 0 | 0 | 0 |
| 2015-01-18 (1897/15) | 31 | 28 | 90.3 | 29 |
| 2015-09-21 (1933/13), 2015-10-15 (1936/51) | 50 | 47 | 94.0 | 47 |
| 2018-11-05 (2096/17) | 19 | 17 | 89.5 | 17 |
| 2018-11-07 (2096/25) | 21 | 19 | 90.5 | 19 |
| 2018-11-09 (2096/68) | 31 | 29 | 93.5 | 29 |
| 2018-12-24 (2103/33) | 31 | 29 | 93.5 | 29 |
| 2019-12-10 (2153/12) | 29 | 28 | 96.6 | 28 |
| 2020-01-22 (2159/15) | 29 | 27 | 93.1 | 27 |
| 2020-08-09 (2187/27) | 28 | 16 | 57.1 | 27 |
| 2022-05-25 (2281/41) | 26 | 25 | 96.2 | 25 |
| 2022-06-10 (2283/34) | 28 | 25 | 89.3 | 25 |
| 2022-06-24 (2286/12) | 29 | 26 | 89.7 | 26 |
| 2022-07-07, 2022-07-14, 2022-07-22 (2287/26, 2288/24, 2289/43) | 29 | 25 | 86.2 | 26 |
| 2022-09-16 (2297/78), 2022-10-06 (2300/24) | 29 | 26 | 89.7 | 26 and 28 |
| 2024-09-27 (2403/53) | 15 | 13 | 86.7 | 13 |
| 2024-11-25 (2412/08) | 24 | 23 | 95.8 | 23 |

"Within 30 days" counts a heading that has a holder on any day from the structure's date to 30 days after (a structure can take effect before the Cabinet is sworn in). The headings with no holder are, in every structure, the ones the President keeps with no gazette that says so (Defence; Mahaweli Development under President Sirisena), plus a few ministries that a restructure renamed or that no appointment names. Recall against hand lists read from the gazettes themselves, not from the parser: Gazette 1897/16 (12 January 2015: 28 Ministers, 10 State Ministers, 9 Deputy Ministers) 47 of 47; Gazette 2188/42 (12 August 2020: 27 Cabinet appointments) 27 of 27; Gazettes 2403/39 and 2411/10 (September and November 2024: 11 and 21 appointments) 32 of 32; each with the right person, the printed office and the gazette as evidence. The review queue is 194 rows and 113 tenures `needs_review`, 67 printed Cabinet titles that match no heading, 24 resignations that close nothing and 7 notices whose names and offices did not pair.

**Known limits.**
- Defence and the other ministries the President keeps by convention have no holder unless a gazette says "in his charge" (Gazettes 2203/33, 2304/58, 2396/27, 2397/41, 2411/09). The archive holds no acting Minister: the parser reads "to act as" and "Acting Minister" (`basis = acting`) but no gazette has one.
- Structure amendments that are `needs_review` (67 of 76) are not served, so appointments to a ministry renamed by one of them cannot match a heading (67 distinct titles); they are in `titles_to_map`. The chain of a ministry is therefore thin in 2016 to 2018 and in 2020 to 2022 until those amendments are approved.
- A new structure can take effect days before the Cabinet is sworn in (2020-08-09, appointments 2020-08-12; 2024-09-27, appointments 2024-09-24): the holders on the structure's own date are carried over (`succession`, needs_review) or absent.
- The state and deputy ministers of a government end with its Prime Minister; a gazette that removes one early is read, but one that was never gazetted is not known.
- Ministry secretaries and Chief Ministers are not read. Provincial Governors and Chief Secretaries are read by the place offices build (§2.5), into their own tables.

### 2.5 Government linked to places (binding contract)

An area profile answers two more questions: **who governs here**, and **what has the government said about this place**. Both come from the gazette archive and join to places by p-code only (`geo.units.code`, `docs.documents.place_codes`, `civic.place_tenures.pcode`); a name is resolved to a p-code once, when a row is read, and nothing joins on a name at read time.

**What the archive supports (read on the local database, 2026-12-04, 39,576 gazettes).**

| Question | Finding | Served |
|---|---|---|
| Gazettes about a place | 23,898 gazettes name a district, division or province in their title (`place_codes`, §1.5): 14,096 land title settlement, 8,660 land acquisition, 512 other, 303 regulations, 232 appointments, 95 elections | yes: by kind and by year, the newest of each kind |
| Who issues them | 29,397 titles open with a body (`Ministry of Lands - ...`). 10,179 do not: almost all are land acquisition notices, whose title opens with `Land Acquisition -` | yes: `civic.gazette_issuers` |
| Provincial Governors | appointed, resigned and removed by Presidential Secretariat gazettes (Article 154B): 32 gazettes, all nine provinces from 2015 on, some from 2010 | yes: `civic.place_tenures` |
| Provincial Chief Secretaries | appointed by Presidential Secretariat gazettes (Provincial Councils Act, No. 42 of 1987, s. 31): 41 gazettes, all nine provinces | yes: `civic.place_tenures` |
| District Secretaries (Government Agents), Divisional Secretaries | **not appointed by gazette**. The archive has 82 and 140 gazettes whose title names them, all issued *by* their offices (pilgrimage and festival regulations, land notices), none appointing a holder | no holder; the response lists them in `not_gazetted`, and their offices appear among the issuers |
| Chief Ministers, provincial ministers | 49 gazettes, 2010 to 2019, issued by the provinces with free-form titles (many acting appointments); no provincial council has sat since 2019 | not read (future) |
| Mayors, chairmen of local authorities | named in Election Commission and provincial Local Government gazettes (90 titles) as lists per council | not read (future; needs local-authority codes, which are not admin p-codes) |
| Ministries with a place in their remit | the title of a ministry sometimes names a region (`... and Sabaragamuwa Development`, `Wayamba Development`, `Megapolis and Western Development`, `Northern Province development`); the Article 44 schedule does not bind the ministry to a unit | not derived: a region word in a ministry's name is not a p-code. What is served instead is where a ministry's gazettes act (`/v2/civic/portfolio-families/{family_key}/places`) |
| Members of Parliament by electoral district | no MP or seat data in the repository (`civic.parliaments` and `civic.seats` are a later build, §2.3) | no (future, with the elections phase) |

**Principles.** Evidence or nothing: every term carries the gazette that began it and the one that ended it, when there is one. What the archive does not print is not filled in: a term can have an unknown start or an unknown end, and the response says so. Public office holders only: the names are those of Governors and Chief Secretaries as the Presidential Secretariat prints them; a name is linked to a person of `civic.persons` only when exactly one matches (the reviewed registry of §2.3 is not extended by this build). The privacy rule of §1.5 holds by construction: a gazette is served here with its title, number, date and kind, never with body text or an excerpt, and the issuers are bodies, never people.

**Schema** (migration `0026_civic_place_government.sql`; owner and grants through `civic.apply_grants()`):

```sql
civic.place_office_rows (doc_id text references docs.documents, notice int, seq int,   -- pk; the review ledger
  act text check (act in ('appoint','resign','remove')),
  office_kind text check (office_kind in ('governor','chief_secretary')),
  name_printed text,                     -- null: the notice did not pair
  place_printed text, pcode text,        -- 'North Western', 'LK6'
  effective_date date, effective_printed boolean,
  page int, quote text, layout text,     -- sentence | rows | columns | unpaired
  person_key text references civic.persons, person_match text check (person_match in ('exact','spelling')),
  checks jsonb, status text check (status in ('validated','needs_review','approved','rejected')), parsed_at timestamptz)
civic.place_tenures (office_kind text, pcode text, seq int,                             -- pk; derived
  name text, person_key text references civic.persons,
  valid_from date,                       -- null: the start is not in the archive
  valid_to date,                         -- null: in office, as far as the gazettes say
  end_known boolean,                     -- false: valid_to is the day by which the term had ended
  ended_by text check (ended_by in ('resigned','removed','replaced','unknown')),
  evidence_doc text references docs.documents, evidence_page int, evidence_quote text,
  end_evidence_doc text references docs.documents, end_evidence_page int, end_evidence_quote text, built_at timestamptz)
civic.gazette_issuers (doc_id text primary key references docs.documents on delete cascade,
  title_hash text,                       -- md5 of the English title the row was derived from
  issuer text, issuer_key text,          -- 'Ministry of Lands', 'ministry-of-lands'; null: the title names no body
  body_kind text check (body_kind in ('ministry','department','presidential_secretariat','elections','provincial',
                                      'district_secretariat','divisional_secretariat','local_authority','other')),
  portfolio_key text, family_key text,   -- the heading of the structure in force on the issue date, and its family (§2.4)
  entity_key text, derived_at timestamptz)   -- the institution of civic.entities
```

`civic.gazette_issuers` is a table of its own and not columns of `docs.documents`, so the documents pipeline (harvest, excerpts) and this derivation never write the same row.

**Place offices (`lanka civic places extract [--all | --doc DOC_ID]`, `lanka civic places build`).** Candidates are the gazettes whose title opens with the Presidential Secretariat (under its spellings) and names a Governor or a Chief Secretary. The English text is read through the read-through (`civic::discover::read_text`), and `civic::place_offices` (pure) parses it: a gazette holds notices, each from "It is hereby notified" to "By order of"; a notice about a Governor (it cites Article 154B or says Provincial Governor; never the Governor of the Central Bank) or a Chief Secretary appoints, accepts resignations or removes. The names (an honorific or a rank opens one), the provinces and the dates of a notice are read as ordered lists and paired by position, as in §2.4: a printed table pairs row by row, and one the text layer read a column at a time keeps the order. Lists of different length pair nothing: the notice becomes one `unpaired` row with `needs_review`. A row is `validated` when its province resolves to a level-1 unit, its date was printed (a date per row, or one date for the notice), the notice paired, the name has at least two words, and the date is within two years before and 60 days after the gazette; an appointment "for the period of" is `needs_review`.

`build` reads the validated and approved rows in date order (ends before starts on the same day) and makes one holder per office at a time: an appointment opens a term and ends the one before it (`replaced`, no end evidence); a resignation or removal by the holder (the same person key, the same name, or a strong match of the name tokens, so `Thiyagarajah` and `Thiagarajah` are one) ends the term with its gazette; a resignation by someone the archive never saw appointed makes a term with `valid_from` null, and ends the open term of another name at an unknown day (`end_known = false`, `ended_by = 'unknown'`). A second appointment of the holder while in office changes nothing.

**Issuing bodies (`lanka civic places issuers [--all]`).** `civic::issuers` (pure) reads the part of the English title before the first separator (a dash with a space on a side, a long dash, a colon) as the body, folds its spelling into `issuer_key` (`Dept.`, `&`, a missing `the`; the Land Title Settlement Department under its many spellings is one key; the Presidential Secretariat likewise), and classifies it by its words. A title that opens with what the notice does (`Land Acquisition -`, `Notice -`, `Order -`) names no body. A ministry is matched as its minister (`Ministry of Lands` as `Minister of Lands`) to the headings of the structure in force on the issue date (or the next one within 30 days), **by the exact words only** (`HeadingIndex`, no close match), and gets the heading's `portfolio_key` and its `family_key`; any other body is matched to `civic.entities` by its entity key (`X Department` also as `Department of X`). The command derives the gazettes that have no row or whose title changed; `--all` derives everything again after `lanka civic build` or `lanka civic appointments build` changed the ministries or the institutions.

**The daily job.** `docs_archive` (§1.4) runs `issuers`, `extract` for the candidates of the last 60 days and `build` right after the excerpts, while the new text is still on the server; a failure is logged in the job's result (`places.error`) and does not stop the archive.

**API** (`lanka-server/src/places_api.rs`; same envelope, `meta.source` and licence as the civic routes; `Cache-Control: public, max-age=300, stale-while-revalidate=86400`, a payload-hash `ETag`, `304` on a conditional request).

- `GET /v2/places/{pcode}/government` for a province, district or divisional secretariat (levels 1 to 3; a malformed code is 400 `invalid_parameter`, an unknown unit 404 `unknown_area`, another level 404 `not_in_coverage`). The payload: `place` and `ancestors` (`pcode`, `level`, `name`, `name_si`, `name_ta`); `offices[]`, the gazetted offices of the place when it is a province, else of its province (`office_kind`, `place`, `scope` = `self` or `ancestor`, `holder`, `terms[]` newest first); a term is `name`, `person_key`, `from`, `to`, `end_known`, `ended_by`, `in_office`, `evidence` and `end_evidence` (`doc_id`, `number`, `page`, `quote`); `not_gazetted[]` (`district_secretary`, `divisional_secretary`: the offices of this place that no gazette fills); `gazettes` (`total`, `restricted`, `by_kind[]` with `label` and `restricted`, `by_year[]` with every year from the first to the last, `recent[]` with at most 3 of each kind: `doc_id`, `number`, `issued_on`, `title`, `title_si`, `title_ta`, `kind`, `restricted`; `search` = `/v2/gazettes?place=<pcode>`); `issuers` (`named`, and `items[]`, the 12 bodies with the most gazettes: `key`, `label`, `body_kind`, `count`, `last_issued`, `family_key`, `portfolio_key` with the day `at` it was in force, `entity_key`); `archive_from`. A ministry is one item over its renames (`key = family:<family_key>`, the label is the family's latest name).
- `GET /v2/civic/portfolio-families/{family_key}/places`: the reverse. `gazettes`, `placed`, `first_year`, `last_year` and `places[]`, the districts and then the provinces the ministry's gazettes name, with `count` and `last_issued` (a gazette about a division counts for its district and province). An unknown family is 404.
- `GET /v2/civic/persons/{key}` gains `place_offices[]`: the place offices of a person of the registry (`office_kind`, `place`, and the term fields).

**Web** (`web-v2`). The area profile of a province, district or division has a section **Government here** (`features/area/GovernmentSection.tsx`): the office tiles (holder, since when, the gazette stamp; "show all terms" opens the full table with unknown starts and ends said in words), the gazettes by year (the title-only part marked) beside the counts by kind (each a link to `/gazettes?place=<pcode>&kind=`), the newest of each kind (a title opens the gazette), and the issuing bodies (a ministry links to its modal on `/government?at=&m=`, an institution to its history `?e=`). The ministry modal shows the districts its gazettes name (`sheet/MinistryPlaces.tsx`), and the person page lists a person's place offices (`features/people/PlaceOffices.tsx`), each linking to the area. While the routes are missing the page shows `src/mocks/places.ts`, marked as sample.

**Results** (local database, 2026-12-04). `lanka civic places extract --all`: 74 candidate gazettes, 73 read (80 notices), 167 rows: 166 validated, 1 `needs_review` (Gazette 2356/13, a Chief Secretary appointed for a fixed period); 12 rows linked to a person. `build`: 122 terms in 18 offices (the Governor and the Chief Secretary of the nine provinces), 17 in office, 8 with no start in the archive, none with an unknown end. `issuers`: 39,576 titles, 29,397 name a body: 17,088 department, 4,549 ministry (3,039 matched to a heading of the structure in force), 2,616 other, 2,502 elections, 1,148 Presidential Secretariat, 984 provincial, 301 local authority, 129 divisional and 80 district secretariats; 18,238 matched to an institution of the civic record (most of them the Land Title Settlement Department). `GET /v2/places/{pcode}/government` answers in 20 to 90 ms on the full local database (the Western Province, the largest, 86 ms).

**Known limits.**
- The archive starts in 2010 and the appointments of January 2019 are not in it: 8 Governor terms have no start (they show as "start not in the archive", ended by the resignation that names them). One candidate has no English text (Gazette 1649/06, a Chief Secretary of 2010).
- A Chief Secretary who retires is not gazetted: the holder shown is the latest gazetted appointment, and a term ends only at the next appointment (`replaced`). A Governor whose resignation was gazetted and who has no gazetted successor shows no holder.
- A name is linked to a person only when the reviewed registry (§2.3) already has exactly one match (12 rows today); the other holders are names as printed, with no person page.
- A ministry is matched to the civic record only when the title prints its full name: `Ministry of Labour` (the short form the Department of Labour's notices use) matches no heading and stays a body by name. About a third of the ministry titles are in that state; none is guessed.
- Land acquisition notices name no issuing body in their title; they are counted among the gazettes about a place and not among the issuers.
- Chief Ministers, provincial ministers, mayors and Members of Parliament are not linked to places yet (see the table above).

**Tests.** Unit: `civic::place_offices` (sentence, numbered list, table read a column at a time, split small capitals, unpaired lists, a fixed period, notices that are not about a place office), `civic::issuers`, `civic::place_run` (terms from events). Database (`LANKA_TEST_DATABASE_URL`): `lanka-ingest/tests/pg_places.rs` (extract, idempotency, build, issuers and their re-derivation) and `places_api::a_place_answers_who_governs_it_and_what_was_said_about_it` (the three levels, counts by kind and year, the family label, 400/404/304, no body text in the response, both reverse reads).

## 3. Views (track D)

These views make the data understandable at a glance. They are built in web-v2 with the existing chart and map stack and the same design system.

1. A **chart for every statistical dataset**: time series, ranking bars and distribution by admin level, next to the map. These come from the observations we already have, so this ships first.
2. **Gazette calendar heatmap**: documents per day since 2015. Click a day to see the list.
3. **Document reader**: the PDF next to its text, with a language switch, revisions, and mentions highlighted, each linking to its place on the map.
4. **Government over time**: an org chart at any date, with a time slider. A flow diagram shows departments moving between ministries across cabinets, and a portfolio timeline shows who held each portfolio.
5. **Place profile, civic tab**: the bodies that govern this p-code, recent gazettes that mention it, and its electoral results. The first two are built (§2.5, the section "Government here" of the area profile).
6. **Stories**: short, sourced explainers built from the above. Every number links to its dataset version.

## 4. Accountability (track E, after C)

- An automated **government website scorecard**, checked weekly: TLS, availability, mobile accessibility (axe), page weight, and whether the site still lists its RTI officer. Results are kept as observations per agency, so the score has history, and agencies with a place are mapped.
- RTI requests and required-meeting tracking, in the same evidence model.

## 5. Order of work

1. B1: migration, harvester (listing and files), CLI, tests against recorded fixtures. The backfill then runs on the SSD store.
2. D1: dataset charts. D2: calendar heatmap and document search and reader. This needs the B API.
3. B2: weekly gazettes, acts and bills, plus the GitHub mirror once approved.
4. C1: civic schema and the review flow for function gazettes. D4 follows.
5. E1: website scorecard.
