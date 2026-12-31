# ADR 0031: Archive-first: nothing permanent on our machines

Status: accepted · 2026-12-18, except the licence-change policy (Decision 7), which is proposed · Builds on: [ADR 0028](0028-github-sole-home-of-public-pdfs.md), [ADR 0029](0029-github-text-and-source-files.md) · Related: [ADR 0032](0032-pdpa-interim-safeguards.md) · Detail: [07 §6](../07-operations.md#6-backups-and-recovery), [07 §9.12](../07-operations.md#912-vector-tiles-built-on-the-server), [07 §9.13](../07-operations.md#913-rebuilding-a-server-from-the-archive)

## Context

- ADR 0028 and ADR 0029 moved the gazette PDFs, the gazette text and the open-licence source files to GitHub and let the server evict its copies once GitHub's digest matched. That left three kinds of data with no home off the server: source files whose licence the public allowlist refuses, the hand-placed inputs (`inputs/`), and extracts that cannot be rebuilt (reviewed, OCR, LLM and manual). It also left the database, whose recovery plan in 07 §6 was pgBackRest and restic to an off-site SSH target. Neither was ever built.
- The owner declined conventional backups: no backup host, no storage box, no second copy on a Mac. Production runs with `LANKA_BACKUPS_ENABLED=0` (07 §6).
- The owner also wants nothing permanent on the Mac. Until now the first server was seeded from the Mac (`sync-store.sh`, a `pg_dump` copied by hand) and tiles were built on the Mac and uploaded.
- 07 §6 called `raw/` "the irreplaceable part" of the store. Once the documents and source files are on GitHub and verified, that is no longer true of the server's copy.

## Decision

1. **Every class of data has one system of record, and it is not a machine we run.**

   | Data | System of record | VPS | Mac |
   |---|---|---|---|
   | Gazette PDFs | `lanka-data-layer/archive-gazettes`, one asset per file ([ADR 0028](0028-github-sole-home-of-public-pdfs.md)) | staging until verified, then cache | nothing |
   | Gazette text | `archive-gazettes`, `text-YYYY-MM.tar.gz` ([ADR 0029](0029-github-text-and-source-files.md)); the text of title-only kinds in `archive-private` ([ADR 0032](0032-pdpa-interim-safeguards.md)) | cache | nothing |
   | Source files under an open licence | `lanka-data-layer/archive-sources`, one release per source | cache | nothing |
   | Source files the allowlist refuses; hand-placed inputs; extracts that cannot be rebuilt (reviewed, OCR, LLM, manual) | `lanka-data-layer/archive-private`, by the same upload and verify mechanism | cache | nothing |
   | Designation-list and freezing-order PDFs (the restricted kinds) | `archive-private`, releases `gazettes-restricted-YYYY` ([ADR 0032](0032-pdpa-interim-safeguards.md)) | staging, then cache | nothing |
   | Portraits | Wikimedia Commons and the other pinned sources in `registry/civic/portraits.yaml`, fetched again by `lanka civic portraits fetch` | derived copy, served from `raw/` | nothing |
   | Grids, vector tiles, evidence, deterministic extracts, analysis results, bulk exports | none: derived, rebuilt by a named command | derived, kept while served | nothing |
   | Database | Postgres on the VPS is the live copy; its recovery copy is a state snapshot in `archive-private` (Decision 4) | live | nothing |
   | Registry, country profile, code | the git repository | checkout | checkout |

2. **Three store classes on the server.** Every blob on the VPS is one of:
   - **staging:** fetched and adopted, not yet verified on GitHub. It is expected to clear within one daily cycle: an upload or verification that fails fails the job, and a file still unverified stays and is counted (`archive.staging_files`; 07 §10.2).
   - **cache:** verified on GitHub with a matching SHA-256 and size, and evictable. Engine code that needs an evicted blob reads it back through the stable URL (public repositories) or the authenticated API (`archive-private`) and checks its hash.
   - **derived:** rebuildable by a named command (Decision 1), kept while it is served.

   Anything else is a defect. `/v2/status` reports the staging files and bytes, the cache bytes, and the bytes of refused-licence source files that no archive holds yet (`archive.staging_files`, `archive.cache_bytes`, `unarchivable_bytes` in the archive totals).

3. **The private repository `lanka-data-layer/archive-private`.** The engine checks through GitHub's API that the repository reports `private: true` before every write. It holds:
   - source files whose licence the public allowlist refuses, one release per source, as in `archive-sources`;
   - the hand-placed raster and OSM inputs, release `inputs`, with `inputs.jsonl` (`lanka sources mirror-inputs`, read back by `lanka sources fetch-inputs`);
   - extracts that cannot be rebuilt, release `extracts`;
   - since ADR 0032, the text of title-only kinds (releases `text-YYYY-MM`, same asset names as the public ones) and the PDFs of the restricted kinds, designation lists and freezing orders (releases `gazettes-restricted-YYYY`), with the deletion plans of `lanka docs restrict` (release `restricted-plans`);
   - the database state snapshots, releases `state-YYYYMMDD` (Decision 4).

   Reading anything back from it needs `LANKA_ARCHIVE_GITHUB_TOKEN`; there is no public fallback ([07 §9.7](../07-operations.md#97-the-archive-token)).

4. **The state snapshot replaces a database backup.** The archive job can take a `pg_dump -Fc --no-owner` of the whole database, without the rows of `ops.run_events`, and upload it to release `state-YYYYMMDD` of `archive-private` (`lanka archive snapshot`; the code is `engine/crates/lanka-ingest/src/srcarchive/snapshot.rs`).
   - **Schedule:** `LANKA_ARCHIVE_SNAPSHOT_EVERY`, an ISO 8601 duration such as `P7D` for weekly. Unset or empty means never, and that is the default in both `docker-compose.yml` and `docker-compose.prod.yml`.
   - **Parts:** at most 1.9 GiB each, below GitHub's 2 GiB asset limit, each uploaded and verified by GitHub's digest, then a manifest `state.json` (parts, SHA-256, bytes, engine version, newest migration, `data_version`). A release without `state.json` is incomplete.
   - **Disk:** the dump is written in parts under the store's `tmp/`, never the worker's tmpfs; the run is skipped (`insufficient_disk`) unless the store has 1.5 × the database size free.
   - **Retention:** the newest 4 complete `state-*` releases are kept (`LANKA_ARCHIVE_SNAPSHOT_KEEP`, default 4). Older releases are deleted only after the new one has been listed back with every asset matching.
   - **Role:** the dump runs as the read-only role `lanka_snapshot` (migration 0030) when `LANKA_ARCHIVE_SNAPSHOT_DATABASE_URL` is set.
   - **Restore:** `lanka archive restore-snapshot` checks every part and the whole dump before anything is dropped, and refuses the live database unless its name is repeated in `--i-understand-this-drops`.

5. **Eviction of the cache.** At the end of the daily job, one sweep runs over the verified PDFs, text, source files and mirrored extracts ([07 §9.7](../07-operations.md#97-the-archive-token)). Blobs at least `LANKA_STORE_CACHE_DAYS` old (default 2; 0 evicts the same night) are deleted, oldest first, and the sweep goes on past that age while the verified local blobs exceed `LANKA_STORE_CACHE_MAX_GB` (default 2 GiB). Each deletion re-checks its guard: the blob is verified with a matching hash and nothing unverified refers to it. Unverified files, portraits, tiles and grids are never deleted. The daily job evicts only with `LANKA_ARCHIVE_AUTOPRUNE=1` (production's default; development keeps 0) and only when `LANKA_ARCHIVE_GITHUB_TOKEN` is set. `lanka archive sweep --dry-run` previews it.

6. **Derived data is built on the server, from the archive.** Vector tiles are built by the worker after every release train, never on a Mac ([07 §9.12](../07-operations.md#912-vector-tiles-built-on-the-server)). A new server is rebuilt from the archive by `infra/v2/rebuild-from-archive.sh`, with nothing copied from a Mac ([07 §9.13](../07-operations.md#913-rebuilding-a-server-from-the-archive)), and `infra/v2/restore-drill.sh --from-archive` proves it. `infra/v2/verify-archive.sh` is the read-only gate before any irreversible local removal: it must exit 0 after a full run.

7. **When a source's licence verdict changes.** *Proposed, awaiting the owner's confirmation.* If a source's licence verdict changes (allowed to denied, or denied to allowed), the files already mirrored stay in the repository they were first published to. A change of verdict only stops future uploads to that repository and drops the source's public metadata line; the asset that is already there stays.

## Consequences

- **The current state is not yet recoverable from the archive.** On 2026-12-18 `archive-private` has no releases: no `inputs` release and no `state-*` snapshot. A real rebuild from GitHub is therefore not yet possible; only drills from a local snapshot directory (`--snapshot-dir`, with `--skip inputs`) run. Filling it (`lanka sources mirror-inputs`, `lanka archive snapshot`, then `LANKA_ARCHIVE_SNAPSHOT_EVERY=P7D`) writes to the private archive and needs the owner's approval.
- **What is lost if the VPS dies.** With a snapshot: everything since that snapshot. A new harvest brings back the documents, but the operations history of that interval is gone. Without a snapshot, the registry, GitHub and the publishers give back the documents, files, text and open datasets after a full harvest and ingest, which takes days. These are lost for good:
  - review decisions (`ops.reviews`, `ops.review_cells`);
  - OCR, LLM and manual extracts (`ops.extracts`), unless already mirrored to `archive-private`;
  - release and version history (`data.releases`, `data.dataset_versions`, `data.changelog`);
  - revised high-frequency values (`data.obs_hf_revisions`);
  - the sighting history of gazettes: `docs.document_revisions`, `first_seen_at` and withdrawals;
  - shared map snapshots (`app.map_snapshots`), analysis records and all operations history.

  The git `metadata/*.jsonl` of the archive repositories is a second copy of the gazette metadata, but no command imports it.
- **One organisation holds the only copy.** GitHub's availability, the ownership of the `lanka-data-layer` organisation, its token and the weekly `verify` workflows are now what recovery depends on. A lost public repository can be refilled from the publishers while they still serve the files, checked against the hashes in the database. A lost `archive-private` cannot be fully refilled: its snapshots and the extracts that cannot be rebuilt exist nowhere else.
- **GitHub's limits apply** (ADR 0028): 1,000 assets per release, under 2 GiB per asset, uploads paced below 80 a minute and 500 an hour. GitHub's Acceptable Use Policies allow it to throttle. Release assets are free.
- **The server's disk stays small.** The documents leave once verified, and the cache is capped. The disk then holds the database, the derived data and a bounded cache.
- **The Mac holds nothing permanent.** The Mac's old backup snapshots and SSD store are not part of recovery. The single-host scripts `backup.sh` and `restore.sh` (07 §6.1) remain for development only.

## Alternatives considered

- **A. GitHub releases, public repositories plus one private one** (chosen). This meets "nothing permanent on our machines", is already built for PDFs, text and source files, and costs nothing. Its limits are those above, and a browser cannot show a PDF from a release in the page (it is served as an attachment without CORS).
- **B. Garage S3 on the platform VPS.** Rejected: it runs on the same VPS, so it is no off-site copy.
- **C. GitHub Pages or git contents.** Rejected: Pages allows about 1 GB per site and a soft 100 GB a month, and a git repository should stay under a few GB. The 26 GB of PDFs fits neither.
- **D. Conventional backups (pgBackRest and restic to an SSH target, the old 07 §6).** Declined by the owner. They were never built.
