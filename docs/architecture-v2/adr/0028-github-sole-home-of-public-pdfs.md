# ADR 0028: GitHub is the only home of the public gazette PDFs

Status: accepted · 2026-12-18 (proposed 2026-12-04) · Extended by: [ADR 0031](0031-archive-first-storage.md) · Supersedes: the Archive row of [ADR 0027](0027-data-organisation-on-github.md) (one tar release per month) · Detail: [13 §1.4](../13-civic-record.md#14-github-is-the-home-of-the-public-pdfs-adr-0028)

## Context

ADR 0027 mirrored each month's PDFs to GitHub as a tar, as an off-site copy. The server kept its own copy of every PDF as well, about 26 GB for 108,000 files. The owner's decision is to rely on GitHub for the public PDFs, to keep everything needed for the data visualisations in our database, and to make the process as autonomous as possible.

A tar per month is the wrong shape for that: a reader who wants one PDF must download a month. Several facts shape the replacement:
- GitHub allows at most 1,000 assets per release and under 2 GiB per asset; the busiest month has 1,282 files and the largest PDFs are 215 to 373 MB.
- For every release asset, GitHub computes a SHA-256 `digest` and reports it through the API, so an upload can be verified without downloading it.
- `https://github.com/<repo>/releases/download/<tag>/<asset>` is a stable URL. It answers `302` to a signed URL that lasts about an hour, served as an attachment without CORS.
- GitHub's documented secondary limits are 80 content-creating requests a minute and 500 an hour; whether asset uploads count is not documented.
- Gazettes are not under copyright (Intellectual Property Act No. 36 of 2003, s. 8(b)); the metadata is CC BY 4.0.

## Decision

1. **One public link per PDF.** Each PDF is a release asset `<doc_id>_<lang>.pdf` of the release `gazettes-YYYY-MM-<lang>` in `lanka-data-layer/archive-gazettes`. A release is chunked (`-2`, `-3`, …) at 950 assets by a deterministic rule that never moves an asset (13 §1.4). Text and manifest of a month are two assets of the release `text-YYYY-MM` (not of a language release, because a month may lack English). Git keeps the metadata, each file with `{sha256, bytes, url, release, asset}`.
2. **GitHub is the sole copy of the public PDFs.** The server keeps the database and the small derived data (extracted text, search index, civic record). A PDF's blob may be deleted from the store once it is verified on GitHub.
3. **Verified means GitHub's digest matched.** `docs.files.mirror_verified_at` is set only after the asset's `digest` and size equalled our SHA-256 and byte count; `mirror_sha256` records which hash was matched. An asset with the right digest that is already there is adopted, a wrong one is deleted and uploaded again. Nothing is pruned before that, and prune re-checks that every row sharing a blob is verified and that no other table references it.
4. **Rate handling assumes the worst case.** Content-creating requests are paced below 80 a minute and 500 an hour (about 9 days for the 108,000-file backfill if uploads count); a `403` or `429` that reads as a rate limit pauses every worker for `Retry-After`, or 1, 2, 4, 8 and 15 minutes, and retries. The pacing is configurable; the measured throughput decides whether the default is relaxed.
5. **Read-through.** Engine code that needs a PDF that has been pruned fetches it from the stable URL, verifies its SHA-256 and size, and caches it in the store. The API serves the local blob when it has one and otherwise answers `302` to the GitHub URL (`404` when neither exists). Only the stable URL is stored or linked, never the signed redirect target.
6. **Integrity is checked by GitHub, for free.** The archive repository carries a weekly Actions workflow (no secrets) that compares every asset's size and digest with the metadata and fails on a mismatch or a missing asset.
7. **Autonomy.** A daily `maintenance` job runs incremental harvest, text extraction, mirror and, with `LANKA_ARCHIVE_AUTOPRUNE=1`, prune. Without `LANKA_ARCHIVE_GITHUB_TOKEN` it skips the mirror and the prune (nothing is deleted that GitHub has not verified) but still harvests.

## Consequences

- The server's disk no longer grows with the archive: about 26 GB of PDFs can be freed, and new ones leave after the day they arrive.
- GitHub becomes the only copy of the PDFs, so GitHub's availability, the organisation's ownership and the weekly verification matter. Losing the repository means re-downloading from documents.gov.lk, which is possible while the site stays up, and the database still holds every checksum to verify what is re-fetched.
- A reader gets a single stable link per PDF; the web links to it and never embeds it across origins.
- Prune is irreversible without the network. The owner runs it by hand first (`--dry-run`, then a month, then everything); the scheduled job prunes only when explicitly enabled.
- The backfill is long (hours at the connection's speed, days if uploads count against the secondary limit), resumable at any point, and leaves one commit per month in the archive repository.
- The `lanka` runtime image is distroless and has neither `git` nor `gh`; the scheduled job needs both on the host that runs the worker (the tools image or a host timer), see the operator note in `infra/v2/.env.example`.
- The old tar release `2026-11` is deleted after the month verifies in the new layout; the tag is removed with it.
