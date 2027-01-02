# 07 — Operations

## 1. Deployment topology

One host, Docker Compose, every port on `127.0.0.1`, host nginx + certbot as the only public listener. Cloudflare (orange cloud) sits in front of the production host; TLS terminates in nginx (certbot); the real client address comes from `CF-Connecting-IP`; DDoS posture is Cloudflare + rate limits + cache. The production specifics, including the memory budget on the shared host, are in [section 9](#9-production-runbook-the-shared-vps).

```yaml
# infra/v2/docker-compose.yml (target shape; `db` exists today)
name: lanka-v2
services:
  db:        # imresamu/postgis:18-3.6.1-trixie (kept) · 127.0.0.1:55432 · mem_limit 6g · shm_size 1g · volume lanka_v2_pgdata
  serve:     # ghcr.io/…/lanka:<tag> · command: lanka serve · 127.0.0.1:8601 · DATABASE_URL as lanka_api
             # volumes: /srv/lanka/store:/store:ro · mem_limit 1g · read_only rootfs · user 10001 · cap_drop ALL
  worker:    # same image · command: lanka worker · no published port · DATABASE_URL as lanka_ingest (+ LANKA_RECIPE_DATABASE_URL)
             # volumes: /srv/lanka/store:/store:rw, /srv/lanka/registry:/registry:ro, lanka_run:/run/lanka
             # mem_limit 2g · cpus 5 · user 10001 · cap_drop ALL
  tools:     # ghcr.io/…/lanka-tools:<tag> · command: lanka-extractd --socket /run/lanka/extract.sock
             # network_mode: none · read_only rootfs · tmpfs /tmp (size 2g) · volumes: /srv/lanka/store:/store:ro,
             # /srv/lanka/store/tmp:/work:rw, lanka_run:/run/lanka · mem_limit 2g · pids_limit 256 · user 10002
             # cap_drop ALL · security_opt no-new-privileges
  valhalla:  # profiles: [batch] · ghcr.io/valhalla/valhalla:<pinned> · 127.0.0.1:8602 · mem_limit 3g
             # started/stopped by the operator or by `lanka recipe run` through `docker compose --profile batch`
  # no backup service: pgBackRest and restic were never built; recovery is the archive (§6, ADR 0031)
volumes: { lanka_v2_pgdata: {}, lanka_run: {} }
```

Two images:

| Image | Base | Contains |
|---|---|---|
| `lanka` | `gcr.io/distroless/cc-debian13` | the `lanka` binary (static-ish; rustls, plus the image's libssl3 for the profile's `fetch.legacy_tls_hosts`), CA certificates, tzdata |
| `lanka-tools` | `debian:trixie-slim` | `lanka-extractd`, `poppler-utils`, `tesseract-ocr` + `-sin` + `-tam`, `gdal-bin`, `tippecanoe`, `pmtiles`; versions pinned and printed by `lanka-extractd --versions` (recorded in every extract/derivation) |

How the worker starts Valhalla without the Docker socket: it does not. Routing recipes are `schedule: monthly|manual`; the operator (or a host systemd timer calling `infra/v2/run-batch.sh`) brings the `batch` profile up, the worker sees the service healthy and runs the queued routing jobs, the script brings it down. The worker never controls containers.

Host layout:

```
/srv/lanka/store/      blob store (LANKA_STORE_DIR)            /srv/lanka/registry/   git checkout of registry/ at the deployed tag
/srv/lanka/valhalla/   routing tiles                           /etc/lanka/v2.env      secrets (0600 root)
/var/cache/nginx/lanka proxy cache                             /var/log/lanka/        JSON logs (journald for containers)
```

nginx (`infra/nginx/lanka-v2.conf`): `location /v2/` and `/mcp` → `127.0.0.1:8601` with `proxy_cache`; `location /dl/` → `alias /srv/lanka/store/` restricted by an allow-list of subtrees (`datasets/`, `releases/`, `tiles/`) — `raw/`, `extract/`, `evidence/`, `tmp/`, `grids/` are never reachable; `location /v1/` unchanged.

## 2. Process model

| Process | Count | State |
|---|---|---|
| `lanka serve` | 1 (N behind nginx `upstream` after scale-out S3) | stateless; catalogue snapshot + mmaps |
| `lanka worker` | exactly 1 leader (advisory lock `lanka_worker_leader`); a second instance idles as standby | all state in Postgres |
| `lanka-extractd` | 1 | stateless; one request at a time per kind |

Zero-downtime deploy of `serve`: start the new container on `127.0.0.1:8611`, health-check, switch the nginx upstream (`nginx -s reload`), stop the old one. `infra/v2/deploy.sh` does this; the worker is restarted between jobs (SIGTERM → finishes the current stage, re-queues the job).

## 3. Job runner

```sql
CREATE TABLE ops.jobs (
  id          bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  kind        text NOT NULL CHECK (kind IN ('ingest','backfill','restandardise','recipe','release','export','tiles','check','maintenance')),
  dedupe_key  text NOT NULL,                 -- e.g. 'ingest:worldbank-wdi', 'export:<dsv>'
  payload     jsonb NOT NULL DEFAULT '{}',
  state       text NOT NULL DEFAULT 'queued' CHECK (state IN ('queued','running','succeeded','failed','cancelled')),
  priority    int2 NOT NULL DEFAULT 100,     -- lower runs first: release 10, ingest 50, export 100, recipe 150, backfill 200
  weight      int2 NOT NULL DEFAULT 1,       -- slots consumed (heavy = 4)
  run_after   timestamptz NOT NULL DEFAULT now(),
  attempts    int2 NOT NULL DEFAULT 0, max_attempts int2 NOT NULL DEFAULT 3,
  locked_by   text, locked_at timestamptz, heartbeat_at timestamptz,
  trigger     text NOT NULL CHECK (trigger IN ('schedule','manual','retry','backfill','train','upstream_change')),
  created_at  timestamptz NOT NULL DEFAULT now(), finished_at timestamptz,
  result      jsonb, error text
);
CREATE UNIQUE INDEX jobs_dedupe ON ops.jobs (dedupe_key) WHERE state IN ('queued','running');
CREATE INDEX jobs_claim ON ops.jobs (priority, run_after, id) WHERE state = 'queued';
```

Claim: `UPDATE ops.jobs SET state='running', locked_by=$1, … WHERE id = (SELECT id FROM ops.jobs WHERE state='queued' AND run_after <= now() AND weight <= $free ORDER BY priority, run_after, id FOR UPDATE SKIP LOCKED LIMIT 1) RETURNING *`. Each running job also holds a session advisory lock on its id; a `running` row whose lock is free is abandoned and is re-queued by the next tick (the foundation's crash-detection idea, generalised from runs to jobs). `LISTEN lanka_jobs` wakes the worker immediately on enqueue; the 60 s tick is the fallback.

`ops.ingestion_runs` and `ops.run_events` stay as the per-run record (an ingest job creates a run); `run_events.stage` gains `extract`, `standardise`, `recipe`, `release`, `export`.

## 4. Health and status APIs

The platform **emits** state; it does not notify anyone. Alert channels, paging, dead-man's switches and uptime checks belong to the owner's separate monitoring system, which polls these endpoints. Consequently `LANKA_ALERT_WEBHOOK`, `LANKA_HEARTBEAT_URL`, `run::raise_alert` and `ops.alerts` are removed ([ADR 0016](adr/0016-status-apis-only.md)).

| Endpoint | Purpose | Shape |
|---|---|---|
| `GET /v2/health` | liveness + readiness for nginx and the monitor; < 5 ms; never cached | `200 {status:"ok", data_version, db:{ok, latency_ms}, store:{ok}, grids_mapped, uptime_s, engine_version, git_rev}`; `503` when Postgres is unreachable or no release is loaded. `?deep=1` adds PostGIS version, migration version, replica lag |
| `GET /v2/status` | health summary; the external probe's main check and the website's `/status` page; cached 30 s in-process | `{overall: ok\|degraded\|failing, public_overall, reasons:[{component, code, params, text}], generated_at, components:[{id, state, since?, code, params}], api, database, store, archive, freshness, version, public_incidents, worker, release, sources, incidents_open, disk, backups}`; see [section 10](#10-monitoring-and-alerting) |
| `GET /v2/status/sources?state=` | per-source freshness | `[{source_id, state, cadence, last_success_at, last_run:{id, status, at}, consecutive_failures, next_check_at, expected:{edition, date}}]` |
| `GET /v2/status/datasets?state=` | per-dataset currency | `[{dataset_id, dsv, published_at, vintage, stale_inputs, review_open, quality:{errors, warnings}}]` |
| `GET /v2/status/runs?since=&source=&status=&cursor=` | run history | paged run records with counts and outcome |
| `GET /v2/status/events?after=<event_id>&level=warn&limit=` | **run-event feed**: append-only, strictly increasing ids, so a poller keeps one integer of state | `[{id, at, level, kind, source_id?, dataset_id?, run_id?, job_id?, message, data}]`; `Accept: application/x-ndjson` supported |
| `GET /v2/status/incidents?open=1` | conditions that persist until resolved | `[{id, kind, subject, opened_at, last_seen_at, closed_at, detail}]` |
| `GET /v2/status/outages` | the same object as `public_incidents` in `/v2/status` (recent `incident` issues of the GitHub repository), cached 10 min, fails soft | `{synced_at, source: github\|unavailable, url, items:[{number, title, state: open\|resolved, opened_at, resolved_at, components[], summary, url}]}` |

`overall` rule (computed, documented, stable): `failing` if the worker tick is older than 5 min, or the last train failed, or any P0 source is `failing`; `degraded` if any source is `failing`/`overdue`/`expected_missing`, the queue's oldest job is > 6 h, disk > 85 %, or the last successful backup is > 36 h old; else `ok`. The HTTP status of `/v2/status` is always 200 (the body says what is wrong) so that a monitor distinguishes "platform says it is failing" from "platform unreachable".

```sql
CREATE TABLE ops.incidents (
  id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  kind text NOT NULL,        -- source_failing | template_miss | url_pattern_broken | expected_missing | recipe_failed |
                             -- cross_check_failed | repro_mismatch | disk_pressure | backup_stale | default_partition_rows
  subject text NOT NULL,     -- source/dataset/recipe id
  opened_at timestamptz NOT NULL DEFAULT now(), last_seen_at timestamptz NOT NULL DEFAULT now(), closed_at timestamptz,
  detail jsonb
);
CREATE UNIQUE INDEX incidents_open ON ops.incidents (kind, subject) WHERE closed_at IS NULL;
```

Incidents open and close automatically (a source that succeeds closes its `source_failing` incident). Backup freshness reaches the database because the backup script ends by calling `lanka ops record-backup --kind pg|store --ok`.

Internal observability (not public): JSON logs to stdout → journald; `GET /internal/metrics` (Prometheus text format, bound to `127.0.0.1:8691`, not proxied) with request histograms by route, pool saturation, cache-hit ratio, job durations, rows staged, grid page faults. It exists so the owner's monitor *can* scrape it; nothing in this design depends on a scraper being present. `pg_stat_statements` + the 250 ms slow-query log stay on.

## 5. Security

Threat model (public data plane): the platform is public, read-only and anonymous; there are no user accounts and no personal data. When the app plane is enabled, the additional assets, threats and controls are those of [12 §11](12-enterprise-and-byod.md#11-security-what-changes). What needs protecting is (1) integrity of published numbers, (2) availability, (3) the host — the realistic attack surface being **untrusted documents** from ~170 upstream sites parsed by C/C++ tools.

### 5.1 Untrusted document handling

| Control | Detail |
|---|---|
| Isolation | PDF, OCR, raster, vector-conversion and tile tools run only in the `tools` container: `network_mode: none`, read-only root filesystem, `tmpfs` scratch, non-root uid, all capabilities dropped, `no-new-privileges`, default seccomp, a process cap (`deploy.resources.limits.pids`), a memory cap. It sees the store read-only plus one writable work directory. It has no database credentials and no secrets. |
| Protocol | The worker talks to `lanka-extractd` over a Unix socket on a shared volume: `{op, input: blob key, args (validated enum, never a shell string), limits}` → `{ok, outputs: [work-dir paths], stats}` or an error. No shell is involved; arguments are passed as argv arrays from a fixed allow-list per op. |
| Per-request limits | wall-clock timeout (60 s PDF text, 300 s OCR, 900 s raster warp, 1,800 s tippecanoe), `RLIMIT_AS`, `RLIMIT_FSIZE`, `RLIMIT_NOFILE`, `RLIMIT_CPU`; max pages 2,000; max output 2 GB; the child is killed and the work directory wiped on any breach. |
| In-process parsers | Pure-Rust parsers only (`calamine`, `csv`, `serde_json`, `quick-xml`, `prost` for OSM PBF, `serde-saphyr` for YAML, `zip`) with explicit caps: decompressed size ≤ 20× and ≤ 4 GB, ≤ 5 M cells per workbook, ≤ 200 MB JSON, entry count and path-traversal checks on archives. `unsafe_code = "forbid"` stays at workspace level. |
| Fetching | Only URLs derived from registry entries (host allow-list = hosts named in `registry/sources/`), HTTPS required except for listed legacy `.gov.lk` hosts, redirects followed only within the allow-list, private/link-local address ranges refused (SSRF), response size capped per source (default 512 MB, 8 GB for rasters/PBF), content-type sniffed against the expected media type. |
| Output handling | Extracted text is data: it is never interpolated into SQL (binary COPY + bound parameters only), shell, HTML without escaping (evidence sheets escape everything and are served on `127.0.0.1`), or LLM prompts without the anchoring gate ([03 §3.3](03-ingestion.md#33-class-c--llm-assisted-human-signed)). |
| Formula/CSV injection | CSV exports prefix cells beginning with `= + - @` (text columns only) with `'`. |

### 5.2 Database and services

- Roles of [05 §7](05-storage-and-performance.md#7-roles-pooling-timeouts): the public process connects as `lanka_api` (read-only, 5 s timeout). A SQL injection in the API — already structurally prevented by prepared statements — could still not write.
- Postgres listens on the compose network and `127.0.0.1:55432` only; `scram-sha-256`; no superuser use by applications.
- No endpoint accepts SQL or a URL to fetch. No `/v2` endpoint accepts a file upload; uploads exist only in the app plane and are handled as untrusted documents ([12 §5](12-enterprise-and-byod.md#5-bring-your-own-data)).
- Containers: non-root, read-only root filesystems, `cap_drop: ALL`, no Docker socket anywhere.
- Host: existing hardening (key-only SSH, ufw allowing 22/80/443, fail2ban, unattended-upgrades) is assumed from the VPS notes **[A]**.

### 5.3 Abuse and availability

nginx `limit_req` zones keyed on `$binary_remote_addr`: `api` 20 r/s burst 60; `heavy` (`/v2/data`, `/v2/radius`, OGC items, grid PNG tiles) 5 r/s burst 20; `mcp` 60 r/min; `dl` connection limit 4 per IP and `limit_rate_after 50m` → `limit_rate 5m`. Responses are cacheable by construction, so the cache absorbs repeated load. `lanka serve` has no in-process concurrency limit or per-route timeout: its API database pool (9.2a) bounds how many queries run at once, each statement stops at the API role's 5 s `statement_timeout` (504 `timeout`), and a request that waits more than 5 s for a pool connection (`acquire_timeout`) gets 503 `unavailable`.

### 5.4 Secrets

`/etc/lanka/v2.env` (root, 0600), injected by Compose `env_file`; never in the repository, images or registry. Contents: the database passwords (`POSTGRES_PASSWORD` and one `LANKA_*_PASSWORD` per role, `LANKA_SNAPSHOT_PASSWORD` among them), upstream API keys (per source, `LANKA_KEY_<SOURCE_ID>`; only the worker gets them), `LANKA_ARCHIVE_GITHUB_TOKEN` (only the worker gets it, 9.7). `LANKA_LLM_*` exists only in the operator's shell when running `lanka extract propose`. Rotation: database passwords by `ALTER ROLE` + env change + restart (documented runbook, twice a year); upstream keys on publisher notice. Logs never print values of `LANKA_KEY_*` (redaction layer in the HTTP client's tracing).

### 5.5 Supply chain

Exact-pinned crate versions (kept) + `Cargo.lock` committed; `cargo deny` (advisories, licences, bans) and `cargo audit` in CI; images pinned by digest; `lanka-tools` rebuilt monthly for Debian security updates (a rebuild that changes a tool version shows up as stale recipes — intended); release binaries built in CI with provenance attestation (as the npm packages already have).

## 6. Backups and recovery

Nothing is backed up onto the server itself. The owner declined the conventional tools (no pgBackRest, no restic, no off-site SSH target, no copy on a Mac), and since 2027-01-02 wants a daily database backup that uses no disk on the server. Recovery rests on the archive ([ADR 0031](adr/0031-archive-first-storage.md)):

- every document, text and source file has its system of record on GitHub: `archive-gazettes` and `archive-sources` (public) and `archive-private` (refused licences, hand-placed inputs, extracts that cannot be rebuilt, and since [ADR 0032](adr/0032-pdpa-interim-safeguards.md) the text of title-only kinds and the restricted PDFs);
- the database's recovery copy is a state snapshot, a `pg_dump` in parts in release `state-YYYYMMDD` of `archive-private` (`lanka archive snapshot`);
- everything else on the server is derived (grids, tiles, exports, evidence, deterministic extracts, analysis results) and rebuilt by a named command.

So the store on the server is no longer irreplaceable: every blob is staging (not yet verified on GitHub, expected to clear within one daily cycle), cache (verified, evictable) or derived. `/v2/status` reports the staging files and bytes and the cache bytes (`archive.staging_files`, `archive.cache_bytes`).

| What | System of record | How it comes back |
|---|---|---|
| Gazette PDFs and text, open-licence source files | `archive-gazettes`, `archive-sources` | read-through on demand, by stable URL, hash checked |
| Refused-licence source files, inputs, extracts that cannot be rebuilt, private text and restricted PDFs | `archive-private` | read-through through the authenticated API (needs `LANKA_ARCHIVE_GITHUB_TOKEN`, [9.7](#97-the-archive-token)); inputs by `lanka sources fetch-inputs` |
| Database | live on the VPS; recovery copy in `archive-private` `state-*` | `lanka archive restore-snapshot` |
| Grids, tiles, portraits, exports, serving projections | derived | the steps of `rebuild-from-archive.sh` ([9.13](#913-rebuilding-a-server-from-the-archive)); tiles also by the worker after every train ([9.12](#912-vector-tiles-built-on-the-server)) |
| Registry, code, infra | git | GitHub |
| Secrets | operator's password manager | re-entered in `/etc/lanka/v2.env` |

**The state snapshot.** The archive job takes one every `LANKA_ARCHIVE_SNAPSHOT_EVERY` (an ISO 8601 duration; production: `P1D`, daily). It is **off by default** (empty in `docker-compose.yml` and `docker-compose.prod.yml`). It needs `LANKA_ARCHIVE_PRIVATE_REPO` and the archive token, and **no disk**: the dump is cut into 64 MiB parts as `pg_dump` writes it, and each part lies in the worker's `/tmp` (RAM) only until GitHub has verified it. The rows of `ops.run_events` are left out. Each part is verified by GitHub's digest before `state.json` goes up. The newest `LANKA_ARCHIVE_SNAPSHOT_KEEP` complete releases are kept (default 4, production 14), and older ones are deleted only after the new one lists back complete. Set `LANKA_ARCHIVE_SNAPSHOT_DATABASE_URL` to the read-only role `lanka_snapshot` (migration 0030). Each upload is a row in `ops.backups` (`kind = 'pg'`, `detail.target = "archive-private"`). When every mirror step of the same night also succeeded, a `kind = 'store'` row says that the files are on GitHub too. Either one older than 36 hours opens a `backup_stale` incident, which also reaches the owner on Telegram ([section 10](#10-monitoring-and-alerting)).

**What is lost when the VPS dies.** With a snapshot: everything since that snapshot. The next harvest brings the documents back, but the operations history of that interval is gone. Without one, a full harvest and ingest from the registry, GitHub and the publishers brings back the documents, files, text and open datasets, which takes days, and the following are lost for good: review decisions, OCR, LLM and manual extracts not yet mirrored, release and version history, revised high-frequency values, the sighting history of gazettes, shared map snapshots, analysis records and all operations history ([ADR 0031, Consequences](adr/0031-archive-first-storage.md#consequences)).

**Not in the archive yet.** `archive-private` has no `inputs` release (the hand-placed raster and OSM inputs, which are on no server either): until `lanka sources mirror-inputs` has run, rebuild with `--skip inputs`.

**Recovery of a lost server.** Provision the host and run `bootstrap.sh`. Then run `infra/v2/rebuild-from-archive.sh --db-url … --store … --replace` against the newest `state-*` release: restore, migrate, inputs, lookups, rasters, tiles, portraits, analyses, serve, exports. Then deploy (9.5). The steps, their options and what a partial rebuild leaves out are in [9.13](#913-rebuilding-a-server-from-the-archive); nothing is copied from a Mac. The script needs `pg_restore`, tippecanoe and `lanka`, which the worker image has and the VPS host does not, so on the VPS it has to run in that image (not yet done there, 9.13).

**The drill.** `infra/v2/restore-drill.sh --from-archive` runs that rebuild into a scratch database and an empty store, starts `lanka serve` and checks it ([9.13](#913-rebuilding-a-server-from-the-archive)). The outcome is recorded with `lanka ops record-backup --kind drill`.

**Production settings.** In `/etc/lanka/v2.env`: `LANKA_ARCHIVE_SNAPSHOT_EVERY=P1D`, `LANKA_ARCHIVE_SNAPSHOT_KEEP=14`, `LANKA_SNAPSHOT_PASSWORD`, `LANKA_ARCHIVE_SNAPSHOT_DATABASE_URL` and `LANKA_BACKUPS_ENABLED=1`. With `LANKA_BACKUPS_ENABLED=0` (the default of `docker-compose.prod.yml`) `/v2/status` reports `backups_off` regardless of the rows in `ops.backups`, and no `backup_stale` incident opens. After a change, run the deploy again: it recreates the serve slot and the worker and sets the role's password.

### 6.1 Scripts

| Script | Does |
|---|---|
| `infra/v2/verify-archive.sh [--psql local\|vps] [--inputs DIR] [--sample N]` | The gate before any irreversible local removal (`prune-mac-archive.sh`, `finish-archive.sh`, a manual clean-up of the inputs). Strictly read-only. It checks that every PDF, text, source file and extract is verified on GitHub (`archive-gazettes`, `archive-sources` or `archive-private`) or proven rebuildable, and that every file of `--inputs` is in the private `inputs.jsonl`. It dispatches and watches the public `verify` workflows and downloads a sample of assets to check them. Exit 0 only when every check ran and found nothing; 1 a check failed; 2 an error; 3 a check was skipped. Only a full run that exits 0 permits removing anything. |
| `infra/v2/rebuild-from-archive.sh --db-url URL --store DIR [--release state-YYYYMMDD] [--snapshot-dir DIR] [--replace] [--skip STEP,...] [--plan]` | Rebuilds a server's database and store from the archive alone ([9.13](#913-rebuilding-a-server-from-the-archive)). |
| `infra/v2/restore-drill.sh --from-archive [--release T] [--snapshot-dir DIR] [--skip STEP,...] [--plan]` | Runs that rebuild into `lanka_drill` and an empty `mktemp -d` store, starts `lanka serve` on `127.0.0.1:8611` and checks health, reverse geocoding, a tile, a portrait and a gazette PDF redirect; then drops the database and removes the store, also on failure ([9.13](#913-rebuilding-a-server-from-the-archive)). |

**Development hosts only.** The single-host scripts below predate archive-first and are not part of recovery. They keep local dumps and store snapshots on a development machine, outside the repository (on the Mac, `/Volumes/externalSSD/lanka-data/backups/`, beside the development store `/Volumes/externalSSD/lanka-data/store/`, to which `<repo>/data/v2` is a symlink), so a `git clean` or a fresh clone never touches them. Production does not run them.

| Script | Does |
|---|---|
| `infra/v2/backup.sh [all\|pg\|store\|verify]` | Dumps the database inside its container, where `pg_dump` matches the server, and reads the dump back before it counts. Then snapshots the store with `rsync --link-dest`, so unchanged files cost nothing and deleted or overwritten files survive in older snapshots. Only new files are hashed. Keeps 14 of each (`LANKA_KEEP`). `verify` re-checks the newest dump and every file of the newest snapshot. |
| `infra/v2/restore.sh pg --db NAME [--dump F] [--replace]` | Restores into a named database. An existing database is only dropped with `--replace`, so overwriting the live one takes its name and the flag. |
| `infra/v2/restore.sh store --to DIR [--snapshot TS]` | Copies a snapshot into an empty directory and checks it against the manifest. |
| `infra/v2/restore-drill.sh` (without `--from-archive`) | Restores the newest local dump into `lanka_drill` and runs `lanka db migrate`, `release list` and `serve rebuild` against it. Compares every table's row count with the dump-time counts; drift fails the drill unless `LANKA_DRILL_TOLERATE_DRIFT=1`. Re-hashes the snapshot, then drops the scratch database. |

They record their outcome with `lanka ops record-backup`. First run on the Mac: a 352 MB dump in 24 s and an 8.2 GB store snapshot in 83 s; the drill passed in 40 s, with all 658 tables matching and 1,452 files verified.

## 7. CI/CD

Tests run on the developer's machine, not in CI (owner decision, 2026-12-31): `scripts/check.sh` runs every check in parallel, and `scripts/ship.sh` runs it, builds and deploys (9.5). A push or a merge deploys nothing and tests nothing on GitHub. GitHub Actions keeps the monitor (10), the package and CLI releases, and a manual full image build; it is never the production scheduler.

| Workflow | Trigger | Does |
|---|---|---|
| `scripts/check.sh` (local) | by hand, and by `scripts/ship.sh` | the whole engine suite with `cargo nextest` against a throwaway Postgres 18 with PostGIS, `cargo fmt --check`, `clippy -D warnings`, every package's tests, the v1 and v2 web builds, web-v2 lint. No Docker. No retries, and a database or tile test that skips itself fails the run |
| `registry-ci` | PR touching `registry/` | `lanka registry validate`, `lanka recipe check`, `lanka connector test` for every changed connector with fixtures, licence-computation check, DAG acyclicity |
| `conformance` | PR, nightly | corpus against PgBackend and PackBackend; OGC ETS (Features Core), DCAT SHACL, Frictionless, STAC, COG validators on a fixture release |
| `images` (a job of `deploy.yml`) | by hand, when a runtime image changed | build `lanka`, `lanka-worker` and `lanka-tools` (linux/amd64, buildx, `type=gha` cache, cargo-chef dependency layers), push to GHCR tagged with the full and 12-character commit sha; the deploy job waits for it (9.5). SBOM and provenance attestation are still to come |
| `bench` | nightly on `develop` | benchmark suite on a fixed fixture database; fails on > 30 % regression |

Deploy: `infra/v2/deploy.sh <tag>` over SSH (extends the existing `infra/deploy.sh` pattern): pull images by digest → `lanka db migrate` (as `lanka_owner`) → sync `/srv/lanka/registry` to the tag → `lanka registry sync` → blue/green `serve` → restart `worker`. Migrations are forward-only and backward-compatible with the previous binary for one release (expand → migrate → contract), so a rollback is "redeploy the previous tag".

Branching and commits follow the repository rules (base `develop`, `main` = production, `type: description`).

## 8. Testing strategy

| Kind | Scope | Where |
|---|---|---|
| Unit | grid vectors (kept, shared JSON with TS), p-codes, periods, units, dims canonicalisation, multiset hash, envelope, locator grammar | each crate |
| Property (`proptest`) | period parse/format round-trip; dims canonicalisation idempotent; multiset hash order-independence and add/remove inverse; range-version invariants (for any sequence of stage/release/reject operations, reading version *k* returns exactly the rows staged for *k*); method invariants ([04 §9](04-enrichment.md#9-testing-methods)); `cell_id` ↔ `cell_bounds` consistency | `lanka-core`, `lanka-ingest`, `lanka-enrich` |
| Golden files | per connector: fixture artifact → expected extract (Parquet hash) → expected rows (dsv). Fixtures are small real files where the licence allows committing them, otherwise synthetic files of the same layout; large real files are cached in CI by sha256 and fetched from the project's own `/dl` | `engine/crates/lanka-ingest/tests/fixtures/<source>/` |
| Template tests | each PDF template edition against one stored page set; asserts cell count, the template's own sum checks, and 5 pinned cells | `registry/templates/**/tests/` |
| Integration (Postgres) | the existing end-to-end test (throwaway database) extended: migrations from 0001 → head with data, range versioning, release train, recipe fixpoint, withdrawal, roles (API role cannot write) | `engine/crates/lanka-ingest/tests/pg_integration.rs` |
| Conformance corpus | request → payload, both backends | `engine/tests/corpus/` |
| **Parity corpus vs v1** | (a) data: every value in `lanka.sqlite` (admin_population, admin_stats, elections, cells sample, cell_lookup sample) equals the v2 value for the mapped indicator — the 8,395/8,395 census comparison generalised; (b) API: recorded `/v1` responses replayed against the Rust `/v1` implementation | `engine/tests/parity_v1/` |
| Parity vs reference platform | for each dc-parity row marked done: record count, period coverage and a sample of values compared with the reference platform's public figures; results stored as `docs/data/parity-report.md` (generated) | `tools/parity/` |
| Reproducibility | nightly rebuild of three random published versions ([01](01-layers.md#reproducibility)) | `check` job |
| Fork test | build a release for a toy second country profile (`country/zz-test/`: 3 levels, 20 units, a 0.01° grid, two datasets) in CI — proves no `LK` assumptions leak into the engine | `engine/tests/fork/` |
| Load | `oha` scenarios against a fixture release | `bench` workflow |
| Security | fuzz targets (`cargo fuzz`) for the period parser, dims parser, locator parser, connector-spec selectors and the PMTiles reader; a corpus of malformed PDFs/XLSX/zips through the sandbox asserting clean failure within limits | `engine/fuzz/` |

## 9. Production runbook (the shared VPS)

The v2 stack runs on the Hetzner VPS it shares with about 20 other projects (15 GB RAM, 8 vCPU, about 55 GB of free disk, Ubuntu 24.04, host nginx, Cloudflare in front). Everything below is written for that: small memory limits, ports on `127.0.0.1` only, nothing installed on the host beyond files in `/etc/nginx` and `/etc/lanka`.

### 9.1 What lives where

| Thing | Where |
|---|---|
| Checkout (deploys reset it to `origin/main`) | `/opt/lanka-data-layer` |
| v1 API container, static v1 bundle | `127.0.0.1:8600`, `web-dist/` (v1 stays reachable at `/v1/`) |
| v2 web app (static) | `/opt/lanka-data-layer/web-v2-dist`, served at `/` |
| v2 engine, blue / green | `127.0.0.1:8601` / `:8611`; the active colour is in `/etc/lanka/serve-colour` |
| Database (PostGIS 18) | container `lanka-v2-db`, `127.0.0.1:55432`, volume `lanka_v2_pgdata` |
| Secrets and settings | `/etc/lanka/v2.env` (root, 0600) |
| Blob store (no gazette PDFs) | `/srv/lanka/store` (uid 10001) |
| Images | pulled from `ghcr.io/prabhavalabs/lanka`, `lanka-worker`, `lanka-tools`, tag = 12-character commit sha; the newest 3 of each are kept. Built by GitHub Actions, never on the host (9.5) |
| nginx pieces | `conf.d/lanka-v2-http.conf`, `snippets/lanka-v2-{headers,locations,csp}.conf`, `lanka-v2-upstream.conf`, proxy cache `/var/cache/nginx/lanka-v2` (2 GB cap) |

The public vhost (`infra/v2/nginx/lanka-data-layer.vhost.conf`) serves the v2 web app at `/`, the engine at `/v2/`, `/app/`, `/dl/` and `/mcp`, and the v1 API at `/v1/` and `/v1/tiles/` unchanged. `/v2/`, `/app/`, `/dl/` and `/mcp` answer with `X-Robots-Tag: noindex, nofollow` (the privacy page promises it). The page carries a Content-Security-Policy that allows only its own origin, the OpenFreeMap tile host and WebAssembly; the hash of the one inline script is computed from the built `index.html` on every deploy (`infra/v2/nginx/csp.mjs`).

### 9.2 Memory budget

Hard container limits (`infra/v2/docker-compose.prod.yml`); typical use is far below them.

| Container | Limit | Notes |
|---|---|---|
| `db` | 3 GB, 4 CPUs | `shared_buffers` 1 GB, `effective_cache_size` 3 GB, `maintenance_work_mem` 256 MB, `work_mem` 16 MB, 100 connections (`postgres/postgresql.prod.conf`, loaded last through `include_if_exists`; see 9.2a) |
| `serve` / `serve-green` | 768 MB, 2 CPUs each | two run for the minute a switch overlaps |
| `worker` | 2 GB, 3 CPUs | `LANKA_WORKER_SLOTS=2`; tippecanoe (up to about 0.5 GB) runs inside it during a tile build, which runs alone (9.12) |
| `tools` | 1.5 GB, 2 CPUs | no network |

Worst case 7.3 GB (8.1 GB during a switch); typically 2 to 3 GB resident plus page cache. Nothing is compiled on the host: GitHub Actions builds the images (9.5). Only the emergency fallback `LANKA_BUILD_LOCAL=1` compiles there (`CARGO_BUILD_JOBS=3`, a few GB of RAM for the final link).

On Linux `lanka` allocates through jemalloc: its background threads give the memory a finished job freed back to the system within about a second (`_RJEM_MALLOC_CONF` in the worker image), where glibc malloc kept the largest job's heap for good. Every `job_succeeded`, `job_retry` and `job_failed` event carries the job's memory under `data.mem` (megabytes): `peak_rss_mb` (the process's peak while the job ran, `exact` when no other job overlapped), `start_rss_mb`, `end_rss_mb`, `end_anon_mb`, `process_peak_mb`, `overlap`. The largest jobs measured (perf/worker-memory, 2026-12-18) are the OSM extract with a new edition, its restandardise and the release train after it (derived recipes over the OSM features), 1.1 to 1.4 GB each in a 2 GiB container; the idle worker then returns to about 120 MB. To see the week's peaks:

```sql
SELECT coalesce(e.source_id, j.kind) AS job, max((e.data->'mem'->>'peak_rss_mb')::float) AS peak_mb, count(*)
FROM ops.run_events e LEFT JOIN ops.jobs j ON j.id = e.job_id
WHERE e.kind IN ('job_succeeded', 'job_failed') AND e.at > now() - interval '7 days'
GROUP BY 1 ORDER BY 2 DESC NULLS LAST LIMIT 20;
```

### 9.2a Database connections

Each process sizes its own pool (`lanka_core::db`); compose sets the size per service, and the variables in `/etc/lanka/v2.env` override it.

| Pool | Default | Setting | Notes |
|---|---|---|---|
| `serve` API (`lanka-api`) | 16 | `LANKA_API_POOL_MAX` | one connection is held for the catalog `LISTEN`; request queries borrow one per statement (5 s `statement_timeout`); a few handlers run two or three statements at once, and the cached `/v2/status` build nine |
| `serve` analysis (`lanka-analysis`) | 6 | — | only when the analysis engine starts |
| `serve` app plane (`lanka-app`) | 8 | — | only with `LANKA_APP_PLANE=on` (off in production) |
| `worker` (`lanka-worker`) | 16 | `LANKA_WORKER_POOL_MAX` | leader, job listener, the release export watcher (its `LISTEN` and build lock) and two sessions per running job: at least 4 + 2 × `LANKA_WORKER_SLOTS` |
| CLI ingest (`lanka-ingest`) | 8 | `LANKA_INGEST_POOL_MAX` | `compose.sh run --rm worker lanka …`, the migrate service |
| archive snapshot | 1 + `pg_dump` 1 | — | daily, when `LANKA_ARCHIVE_SNAPSHOT_EVERY` is set |

Idle connections go back to Postgres after 120 s (`min_connections` 2 for the API pool stay open). sqlx hands idle connections out oldest-first, so a steady trickle of requests keeps a burst's connections warm until `max_lifetime` (30 min) recycles them; the pool maximum, not the idle timeout, is what bounds the total.

`max_connections` is 100 in production, 3 of them reserved for superusers, so 97 for the application roles. The worst case, with the analysis engine on:

```
serve (16 + 6) x 2 (blue and green overlap)  44
worker                                       16
CLI ingest                                    8
snapshot pool + pg_dump                       2
                                             --
                                             70  of 97 usable
```

That needs every pool full at the same moment during a switch. The rest is room for `psql`, the migrate service and the app plane if it is switched on. The worst-case `work_mem` (16 MB each) still fits the 3 GB limit beside `shared_buffers` 1 GB, since the pools, not `max_connections`, cap how many are open.

A change to `max_connections` needs a database restart, which a routine deploy does not do: edit `postgres/postgresql.prod.conf`, deploy, then run `docker restart lanka-v2-db` when no job is running, and check `/v2/health`.

Check usage (read-only):

```bash
docker exec lanka-v2-db psql -U lanka -d lanka -Atc "show max_connections"
docker exec lanka-v2-db psql -U lanka -d lanka -c \
  "select usename, application_name, state, count(*) from pg_stat_activity
   where backend_type = 'client backend' group by 1, 2, 3 order by 4 desc"
```

`lanka-api` should stay at or under 16 per `serve` container (32 during a switch) and `lanka-worker` at or under 16. A connection that is `idle` for days is the API's `LISTEN` session, which is expected. `remaining connection slots are reserved` in the `serve` or worker logs means the sum was hit.

### 9.3 First deploy

*History.* The first server was seeded from the Mac as below. That is no longer how a server is built: a new server is rebuilt from the archive, with nothing copied from a Mac ([9.13](#913-rebuilding-a-server-from-the-archive), [ADR 0031](adr/0031-archive-first-storage.md)). Steps 1 to 3 are kept as a record.

On the Mac, with the local database up:

1. Finish the gazette mirror (`lanka docs mirror`) so the PDFs are on GitHub. Anything not verified there is not copied to the server (`sync-store.sh` prints how many).
2. `infra/v2/backup.sh pg`, then copy the newest dump and its checksum: `rsync -avP /Volumes/externalSSD/lanka-data/backups/pg/<ts>.dump{,.sha256} vps:/root/`.
3. `infra/v2/sync-store.sh --dry-run`, then `infra/v2/sync-store.sh` (about 7.4 GB; `--lean` about 5.7 GB).

On the server, as root, once this change is merged (the merge itself deploys v1 as before and publishes `web-v2-dist`; v2 is skipped while `/etc/lanka/v2.env` is missing):

```bash
cd /opt/lanka-data-layer && git fetch origin && git reset --hard origin/main
infra/v2/bootstrap.sh --dump /root/<ts>.dump     # env, store dir, db, pull the image, migrate, restore, migrate
bash infra/deploy.sh main                         # pulls the images, nginx files, migrate, blue/green, worker
infra/v2/compose.sh ps                            # db, serve or serve-green, worker, tools all healthy
curl -fsS http://127.0.0.1:8611/v2/health         # green is the first colour; 8601 on the next deploy
```

Then swap the vhost (9.4), set the repository variable `V2_ENABLED=true` (the workflow then also checks `/v2/health` and the shell), and add the archive token (9.7).

### 9.4 Swapping the live vhost

The TLS lines in the template are copied from the live file and certbot keeps managing them. Do this only after the first deploy has installed the nginx pieces.

```bash
cd /opt/lanka-data-layer
V=/etc/nginx/sites-available/lanka-data-layer
BAK=/root/lanka-data-layer.vhost.$(date -u +%Y%m%dT%H%M%SZ).bak
cp -p "$V" "$BAK"                                   # 1. back up the live vhost
# 2. the certbot lines must be identical (no output = identical)
diff <(grep -E '^\s+(listen|ssl_|include|return).*Certbot' "$V") \
     <(grep -E '^\s+(listen|ssl_|include|return).*Certbot' infra/v2/nginx/lanka-data-layer.vhost.conf)
install -m 0644 infra/v2/nginx/lanka-data-layer.vhost.conf "$V"   # 3. swap
nginx -t && systemctl reload nginx                  # 4. test, then reload (nginx -t failing changes nothing live)
curl -fsS https://lanka-data-layer.prabhavalabs.com/v1/health && \
curl -fsS https://lanka-data-layer.prabhavalabs.com/v2/health && \
curl -fsSI https://lanka-data-layer.prabhavalabs.com/ | grep -i content-security-policy
```

If `nginx -t` fails, restore at once; nothing has been reloaded yet:

```bash
cp -p "$BAK" "$V" && nginx -t && systemctl reload nginx     # rollback
```

The same command rolls back a swap that loaded but misbehaves; v1 keeps working through either. Cloudflare is in front (orange cloud): purge its cache for `/` after the swap if the old site still shows. `certbot renew --dry-run` confirms certbot still manages the file.

### 9.5 Routine deploys

After merging, from an up-to-date `main` on the developer's Mac:

```bash
scripts/ship.sh                      # check, build, deploy
scripts/ship.sh --rollback <sha>     # back to one of the last 3 commits shipped (9.6)
```

1. It refuses a checkout with changes or one that is not `origin/main`.
2. `scripts/check.sh` runs every check (§7). A tree that already passed is not tested again. At the same time `scripts/build-linux.sh` cross-compiles `lanka` and `lanka-extractd` for the server (x86_64, glibc 2.41) with cargo-zigbuild. When nothing under `engine/` changed since the live commit, that build is skipped and the live images are reused.
3. Only when all of it passed, the web bundles and the binaries go to `/srv/lanka/ship/<sha>/`.
4. `infra/deploy.sh` runs there with `LANKA_SHIP` set: it makes `lanka:<sha>`, `lanka-worker:<sha>` and `lanka-tools:<sha>` from the `lanka-base` images plus the new binary (`infra/v2/ship.Dockerfile`), starts the binary once in its image, and then does the usual migrate and blue/green switch. No engine code is compiled or pulled on the host.
5. It checks that the public site answers with the new commit.

Needed on the Mac: `brew install postgresql@18 postgis tippecanoe poppler tesseract cargo-nextest zig`, `cargo install cargo-zigbuild --locked`, and the `vps` ssh alias.

**When a runtime image changes.** The `lanka-base` images are the last ones GitHub built in full. When `infra/v2/Dockerfile` or `tools.Dockerfile` changes (a Debian package, tippecanoe, `gh`), `ship.sh` stops and says so. Run the manual workflow once: `gh workflow run deploy.yml`. It builds the full images, pushes them to GHCR tagged with the commit sha, deploys them, and makes them the new bases. It runs no tests, so run `scripts/check.sh` first.

Why cargo-chef: the buildx `type=gha` cache exports image layers, not `RUN --mount=type=cache` contents, so the old cache-mount trick would start cold on every runner. The Dockerfiles therefore compile the dependencies in a layer of their own (`cargo chef prepare` then `cook`); that layer is reused until `Cargo.lock` or a manifest changes. This needs no third-party cache-dance action and works the same for a local `docker build`.

`infra/deploy.sh` on the host:

1. resets the checkout to the commit;
2. makes the three images from the shipped binaries, or, from the manual workflow, pulls them for the commit's 12-character sha, before anything that serves is touched (a commit without images stops here);
3. publishes the shipped web bundles as `web-dist/` and `web-v2-dist/` (the manual workflow has them built in a throwaway node container);
4. rebuilds the v1 API and checks `/v1/health`;
5. when `/etc/lanka/v2.env` exists: installs the nginx pieces (reloading nginx only after `nginx -t` passes, restoring the old files if it fails), then `infra/v2/deploy.sh <sha>`: database up, `lanka db migrate`, new colour started and health-checked, nginx upstream switched, old colour stopped, tools and worker recreated (the worker re-queues what it was running);
6. keeps the newest 3 images of each repository.

Without the env file the v2 steps are skipped and the deploy is the v1 deploy it always was.

**Can the host pull?** A package GitHub Actions publishes to a public repository is NOT automatically public: a new organisation package starts private and only inherits repository access for signed-in users. Two ways to let the host pull; do exactly one, once, after the first `images` run has created the packages:

- Make the three packages public (nothing secret is in the images; the code is public). In the organisation, Packages, open `lanka`, `lanka-worker` and `lanka-tools` in turn, Package settings, Danger Zone, Change visibility, Public. Needs an organisation owner. The host then pulls anonymously and no token exists to rotate.
- Or keep them private and give the host a token: a classic personal access token with only `read:packages` from an account that can read the repository. Put `LANKA_GHCR_USER=<github user>` and `LANKA_GHCR_TOKEN=<token>` in `/etc/lanka/v2.env` (edit it as root; never paste the token into a shell command or a log). `infra/v2/compose.sh` then runs `docker login ghcr.io` for the deploy, with the token on stdin and a private config dir `/etc/lanka/docker`, so the host's own `/root/.docker/config.json`, which other projects here rely on, is not rewritten. The host already holds a `ghcr.io` login for other projects; if its token has `read:packages` and can see these packages the pull may work with neither step, which `docker pull ghcr.io/prabhavalabs/lanka:<sha>` shows.

**Emergency local build.** If GHCR or the `images` job is down and a deploy cannot wait: `LANKA_BUILD_LOCAL=1 bash infra/deploy.sh <ref>` builds `lanka:<sha>`, `lanka-worker:<sha>` and `lanka-tools:<sha>` on the host as before (three cargo jobs, expect a long, loud compile on a shared box), deploys them, then drops lanka's own build cache older than a week. Nothing ever selects this path automatically; the pull failure message only names it.

### 9.6 Rollback

Migrations are forward-only and compatible with the previous binary for one release, so a rollback is a redeploy of an earlier commit. For one of the last 3 commits shipped, `scripts/ship.sh --rollback <sha>` reuses the images and bundles that are still on the server. For an older commit whose images are in GHCR (every commit the workflow built):

```bash
cd /opt/lanka-data-layer && bash infra/deploy.sh <sha>     # short or full sha of the commit to return to
```

This resets the checkout to that commit, pulls `ghcr.io/prabhavalabs/lanka*:<12-char sha>` (a few seconds when the host still has them), rebuilds the web bundles from it and does the blue/green switch. Commits older than the move to GHCR have no images there: use the emergency local build for those. The next merge to `main` deploys `main` again. Only the vhost is not part of this (9.4 has its own rollback). A database that must go back is a restore (section 6), not a deploy.

### 9.7 The archive token

The daily `maintenance` job (harvest, text, mirror to GitHub, optional prune) runs every day whether or not a token is set. Without `LANKA_ARCHIVE_GITHUB_TOKEN` it does everything except the GitHub steps (mirror of PDFs, text and dataset sources, and the prune): its result records `"mirror": {"skipped": "no_token"}`, the job still succeeds and `/v2/status` shows `archive.mirror: "off"`. `LANKA_ARCHIVE_ENABLED=0` switches the whole job off. The worker image carries `git` and `gh` for it, and commits to the archive clones under `/store/archive-gazettes` and `/store/archive-sources` as `Lanka Data Layer archive`. The token must be a fine-grained personal access token whose resource owner is the `lanka-data-layer` organisation, for the repositories `archive-gazettes`, `archive-sources` and `archive-private` (plus one per collection named in `LANKA_ARCHIVE_EXTRA`, such as weekly gazettes, acts and bills; 13 §1.6), with Contents read/write and Workflows read/write.

```bash
infra/v2/set-archive-token.sh          # prompts, hidden; stores it in /etc/lanka/v2.env; recreates the worker (--no-build)
infra/v2/set-archive-token.sh --clear  # GitHub mirror off again (harvest keeps running)
```

`set-archive-token.sh` takes the worker's deployed image via `deployed_images` and recreates the container with `--no-build`; if no worker is running it refuses before touching `/etc/lanka/v2.env` so a deploy must run first. Production enables `LANKA_ARCHIVE_AUTOPRUNE=1` on the worker by default (`docker-compose.prod.yml`; development keeps `0` in `docker-compose.yml`), while the token guard ensures nothing is pruned unless `LANKA_ARCHIVE_GITHUB_TOKEN` is set. After mirroring, the daily job runs a store-wide cache sweep over all verified local PDFs, extracted text and dataset source files: cache age is measured from `max(verified_at, mtime)` so recently verified backfills and recently restored read-through blobs are ordered as fresh for age-based eviction, blobs at least `LANKA_STORE_CACHE_DAYS` old (default `2`; `0` evicts the same night) are deleted oldest-first after re-checking their deletion guard, and eviction continues past the age window (evicting fresh blobs oldest-first too) while the combined verified local cache exceeds `LANKA_STORE_CACHE_MAX_GB` (default `2` GiB). Rows still marked local whose blob is already gone from disk are repaired to `local = false` (`already_absent`), unless `raw/` or `text/` under the store root does not exist or is empty (the archive clones live under `/store`, so `/store` itself is never empty); when that guard trips or no token is set, the sweep is skipped and recorded in the job result as `sweep: {"skipped": "store_not_ready"}` or `{"skipped": "no_token"}` (and surfaced in `/v2/status` under `archive.counts.sweep_skipped`). Unverified files, blobs shared with an unverified row, portraits, tiles and grids are never deleted. `LANKA_ARCHIVE_AT` (UTC, default 01:30) moves the run. The job's result is in `/v2/status` and the worker log.

**Preview and staged rollout of auto-prune.** Preview a sweep at any time with `lanka archive sweep --dry-run` (read-only, no token required): it prints the candidate count, bytes and what would be evicted per class (PDF, text, source, extract) under the current `LANKA_STORE_CACHE_DAYS` and `LANKA_STORE_CACHE_MAX_GB`. Without `--dry-run`, `lanka archive sweep` runs the real sweep under the same `LANKA_ARCHIVE_GITHUB_TOKEN` guard as the daily job. Roll out auto-prune in production in three steps via `/etc/lanka/v2.env`:

1. Set `LANKA_ARCHIVE_AUTOPRUNE=0` while enabling the token and confirming nightly mirror runs succeed cleanly.
2. Switch to `LANKA_ARCHIVE_AUTOPRUNE=1` with a wider cap `LANKA_STORE_CACHE_MAX_GB=10`, run `lanka archive sweep --dry-run` first, and observe `sweep` in the job result and `archive.cache_bytes` / `archive.staging_files` in `/v2/status` over a couple of nights.
3. Lower `LANKA_STORE_CACHE_MAX_GB=2` (or remove the override to use the default `2` GiB cap) once eviction and read-through look healthy.

**Reading back private files needs the token.** Everything evicted from the store after it was verified in the private archive (`LANKA_ARCHIVE_PRIVATE_REPO`) can only be read back from that repository, through GitHub's authenticated API, and only with `LANKA_ARCHIVE_GITHUB_TOKEN`; there is no public fallback. That covers the extracts that cannot be rebuilt, the source files whose licence keeps them out of the public archive, the hand-placed inputs, and since ADR 0032 the text of title-only kinds and the restricted PDFs. Host CLI paths that read such a file, for example `lanka extract propose` or `lanka review open`, fail without a token once the local copy is gone; run them in the worker container (which has the token) or export the token in the shell first. (When neither `LANKA_ARCHIVE_GITHUB_TOKEN` nor `GH_TOKEN` is set, the engine asks `gh auth token`, so a shell where `gh` is logged in to an account that can read `archive-private` works too; the worker has no such login.) The same reads fail in the worker after `set-archive-token.sh --clear`: clearing the token stops the mirror and the sweep, and also every read-back from the private archive. The public archives are unaffected: their read-through uses the stable URLs.

The clone under `/store/archive-gazettes` is a cache and is reset (`git reset --hard`) to origin at the start of every run; never edit it by hand. To run the job now outside its daily schedule, enqueue it with `lanka jobs enqueue archive`. A `403 … personal access token` error stops the mirror run and means `LANKA_ARCHIVE_GITHUB_TOKEN` lacks Contents write permission on that repository.

### 9.8 Logs and status

| What | How |
|---|---|
| Engine, worker, tools | JSON on stdout: `infra/v2/compose.sh logs -f --tail 200 serve serve-green worker tools` (Docker json-file, 20 MB x 5 per container) |
| Database | `docker logs lanka-v2-db` (slow queries over 250 ms, checkpoints, autovacuum) |
| nginx | `/var/log/nginx/access.log` and `error.log` (the host's, shared) |
| Deploy | the terminal that ran `scripts/ship.sh` (check logs in `engine/target/checks/`); nothing is kept on the host |
| Platform state | `curl -s http://127.0.0.1:8601/v2/status` (or `:8611`), the endpoint the owner's monitor polls |

### 9.9 Files

| File | Purpose |
|---|---|
| `infra/deploy.sh` | the whole deploy (v1 and v2) |
| `infra/v2/deploy.sh` | blue/green switch for v2 only (pulls `<tag>` from GHCR; `local` uses images built on the host) |
| `infra/v2/Dockerfile`, `infra/v2/tools.Dockerfile` | the three images (targets `serve`, `worker`; cargo-chef dependency layers) |
| `scripts/check.sh`, `scripts/build-linux.sh`, `scripts/ship.sh` | local checks, Linux build, deploy (9.5) |
| `.github/workflows/deploy.yml` | by hand: full `images` build, push to GHCR, deploy |
| `infra/v2/compose.sh` | `docker compose` with the right files and env file; `registry_auth` for a private package |
| `infra/v2/bootstrap.sh` | one-time server preparation, with an optional dump restore |
| `infra/v2/rebuild-from-archive.sh` | rebuild a server's database and store from the GitHub archive alone (9.13) |
| `infra/v2/sync-store.sh` | Mac to server copy of the part of the store the server needs (tiles are built on the server since 9.12); superseded for production by `rebuild-from-archive.sh`, kept for development and for seeding a new server |
| `infra/v2/set-archive-token.sh` | archive job on or off |
| `infra/v2/finish-archive.sh`, `infra/v2/prune-mac-archive.sh` | copy the verified-on-GitHub state to production and prune the server; free the Mac's copies (9.11) |
| `infra/v2/docker-compose.prod.yml`, `postgres/postgresql.prod.conf` | memory and CPU limits, small PostgreSQL |
| `infra/v2/nginx/` | vhost, http-level config, locations, headers, CSP generator, and the nginx tests (`test/run.sh`, `test/vhost.sh`) |

### 9.9a IPv6-only fetch hosts (CBSL)

`www.cbsl.gov.lk` (AWS CloudFront and WAF) answers HTTP 403 to the server's IPv4 address and 200 to its IPv6 address, with the same user agent and headers; the five `cbsl-*` sources failed with 403 until the worker fetched over IPv6. Two parts make that work:

- **`LANKA_FETCH_IPV6_HOSTS`** (worker environment, default `www.cbsl.gov.lk`): comma-separated exact host names, case-insensitive; empty turns it off. `lanka-ingest`'s `Http` fetches those hosts, in discover and in fetch, with a client bound to the unspecified IPv6 address, so only AAAA records are used. glibc would otherwise prefer IPv4 over a ULA-sourced IPv6 path. It combines with `fetch.legacy_tls_hosts` (a host in both gets the platform TLS stack over IPv6).
- **The `egress6` network** (`infra/v2/docker-compose.yml`, name `lanka_v2_egress6`): IPv6 only (`enable_ipv4: false`), ULA subnet `fd4c:6c64:6c00::/64`, masqueraded by Docker (29.x). Only the worker joins it, besides `default`; the default network is unchanged. `compose up` creates the new network and recreates only the worker. Check from the host with a throwaway container: `docker run --rm --network lanka_v2_egress6 curlimages/curl -6 -sI https://www.cbsl.gov.lk/` should answer 200.

### 9.10 One-time cleanup after the move to GHCR, and the WAL

Run once, as root on the VPS, after the change that moves the builds to GitHub is merged AND one deploy from it has succeeded (check `infra/v2/compose.sh ps` and that the containers use `ghcr.io/...` images).

**Postgres WAL.** The production override now sets `max_wal_size = 1GB`, `min_wal_size = 256MB`, `checkpoint_timeout = 10min` (`postgres/postgresql.prod.conf`). Nothing else pins WAL here: on the host `archive_mode` is off, `wal_keep_size` is 0, `max_slot_wal_keep_size` is unlimited but there are no replication slots. The 3.8 GB of `pg_wal` is only the old 4 GB ceiling plus a large restore. The settings need a reload (they are not restart-only), and the files shrink at the next checkpoints:

```bash
docker exec lanka-v2-db psql -U lanka -d lanka -Atc 'select pg_reload_conf()'
docker exec lanka-v2-db psql -U lanka -d lanka -Atc 'show max_wal_size'     # 1GB; if still 4GB, the container holds the old file (git reset replaces it, a single-file bind mount keeps the old inode): recreate it as below, then rerun the checks
docker exec lanka-v2-db psql -U lanka -d lanka -Atc 'checkpoint'
docker exec lanka-v2-db psql -U lanka -d lanka -Atc 'checkpoint'            # a second one: segments are recycled or removed at checkpoints
docker exec lanka-v2-db du -sh /var/lib/postgresql/18/docker/pg_wal          # expect about 1 GB, then falling towards 256 MB as it idles
```

(`checkpoint` needs a superuser; `lanka` is the container's.) The mount of `postgresql.prod.conf` is read at container start, and a `git reset` replaces the file, which a single-file bind mount does not see until the container is recreated. If `show max_wal_size` still says 4GB: `infra/v2/compose.sh up -d --no-deps --force-recreate db` (a clean shutdown with a checkpoint, a few seconds of downtime, the engine reconnects), then the `checkpoint` and `du` lines again.

**Build cache.** Docker's `builder prune` is host-wide, and this host carries about 20 projects' cache. Filter on the description, which records the command and the cache-mount id, so only lanka's records match. First look, read-only:

```bash
docker buildx du --filter 'description~=(lanka-cli|lanka-extractd|lanka-cargo-)'
```

then remove exactly that list:

```bash
docker builder prune -f --filter 'description~=(lanka-cli|lanka-extractd|lanka-cargo-)'
```

`lanka-cli` and `lanka-extractd` match the `cargo ... -p lanka-cli` and `-p lanka-extractd` steps of the old and new Dockerfiles, `lanka-cargo-` the cache mounts `lanka-cargo-registry` and `lanka-cargo-git`. The filter was tested on throwaway cache mounts: a record with another id survived. Do not run an unfiltered `docker builder prune` here.

**Locally built images.** After the first GHCR deploy, the old `lanka:<sha>`, `lanka-worker:<sha>` and `lanka-tools:<sha>` are no longer used (the keep-3 rule would otherwise hold them for a long time):

```bash
docker images --format '{{.Repository}}:{{.Tag}}' | grep -E '^lanka(-worker|-tools)?:[0-9a-f]{12}$'      # review the list
docker images --format '{{.Repository}}:{{.Tag}}' | grep -E '^lanka(-worker|-tools)?:[0-9a-f]{12}$' | xargs -r docker rmi
```

The pattern requires the exact repository names and a 12-hex tag, so `lanka-data-layer-api`, `lanka-weather-*`, `lanka-price-lens` and the `ghcr.io/...` images do not match, and `docker rmi` refuses an image a container still uses.

### 9.11 Finishing the archive move: verified state to production, then prune

Production was restored from a dump taken while the gazette backfill was still running (2026-12-04 12:02 UTC), so most of its `docs.files`, `ops.artifacts` and `ops.extracts` rows read "not verified": PDF links answer `404` because `mirror_url` is only exposed for a verified file, and the server still holds gazette text (about 2.8 GB), the allowlisted source files (about 0.97 GB) and extracts that GitHub or a rebuild can replace. The production database has also grown its own rows since (harvests, ingests), so it is never overwritten: the state is exported from the owner's database and applied as an **update only**.

**Tools.**

| Tool | What it does |
|---|---|
| `lanka archive export-state --out F` | Writes the verification state as JSON lines (gzip when `F` ends in `.gz`): `docs.files` `mirror_*` and the text mirror columns, `docs.text_archives`, `ops.artifacts` `mirror_*`, `ops.extracts` `rebuild_*` and `mirror_*` (the private copy of a non-rebuildable extract, migration 0028), each with the row's hash. Format 2; a format-1 file (no extract mirror) still imports. Read-only. |
| `lanka archive import-state F [--dry-run]` | Applies it. A row matches on its natural key (`doc_id` + `lang`, artifact id, extract id) **and** an equal hash (PDF `sha256`, `text_sha256`, artifact and extract `sha256`; an extract proof also needs the same `extractor_ver`, an extract mirror only the same `sha256`); another hash is counted as a mismatch and left alone. A verification that is already as new or newer is kept (never downgraded). Rows the export lacks are never touched; rows the database lacks are never created, except missing `docs.text_archives` rows, which are inserted (an existing one with another sha256 is left alone and its files stay unverified). One transaction; `--dry-run` rolls it back, so its counts are the real run's. |
| the `local` flags | Not copied. For every matched row, `local` and `text_local` are recomputed from what the **target's own store** holds, so on the server they are true to the server (rows production has and the export lacks keep their flags). |
| `lanka archive status` | `key=value` counts (pending files, unverified PDFs and text, verified, local) for the scripts; `--json`. |
| `lanka archive prunable-keys pdf\|text` | Store keys of the blobs GitHub holds verified, under the `docs prune-local` rule, for the snapshot clean-up. |
| `infra/v2/finish-archive.sh` | The server side, run from the Mac (below). |
| `infra/v2/prune-mac-archive.sh` | The Mac side (below). |

**Run it, in this order, after the backfill has finished** (the backfill pid file is `/Volumes/externalSSD/lanka-data/run/archive-mirror.pid`; the scripts refuse while it is alive):

1. Merge the PR that adds these commands and wait for the deploy: the one-off container uses the running worker's image, which must know `lanka archive`. The excerpt change (gazette search, migration 0024) must be merged and deployed too before step 5.
2. Preview, which changes nothing: `infra/v2/finish-archive.sh`. It checks that no file is pending and none is unverified (with `--allow-unverified` it goes on anyway), runs `lanka docs text-verify --record` locally when text is unverified (only with `--apply`), exports the state, copies it with `scp` over `ssh vps`, and prints the import's **dry-run table**. Read the table: `mismatch` rows are left alone and need an explanation, `missing` rows are not in production.
3. `infra/v2/finish-archive.sh --apply`. It asks before each real step and prints the dry run of every destructive one first: the import; the excerpt backfill (step 5, below); `docs prune-local` (PDFs: the server holds none, this settles the flags); `docs prune-local --text`; `sources prune-local`; `sources prune-extracts`. Then it verifies: a sample of production PDF URLs answers `302` to `github.com`, one pruned text is read back through GitHub (its month is pruned again afterwards), and `df` before and after.
4. `infra/v2/prune-mac-archive.sh` (dry run), then `--apply`, once the server is confirmed.
5. The daily archive job: `infra/v2/set-archive-token.sh` on the server if the token is not set (9.7); the script prints the instruction and never touches the token.

**Excerpts before text.** Gazette search keeps a short excerpt per file in the database (`docs.files.search_excerpt`, migration 0024, added by the search change). It is cut from the text blob, so the backfill has to run on the server **before** the text is pruned, or each excerpt would need a GitHub round trip. Step 5 of `finish-archive.sh` is a clearly marked placeholder: pass the backfill's command with `--excerpt-cmd 'docs <backfill command> lk-gazette-extraordinary'` (it runs in the same one-off container), or `--excerpts-done` if it already ran. Without either, the script skips the text prune (it still prints that prune's dry run for the numbers) and finishes the rest; re-run with the flag later.

**The Mac.** The owner wants no master copy of the PDFs on the SSD. `prune-mac-archive.sh` runs `lanka docs prune-local --text` on the Mac's store and then removes, from each backup snapshot `backups/store/<ts>/`, exactly the files whose sha256 is a verified mirrored PDF or text (the same list the prune uses; a blob that anything else references, or that is not verified, is kept), because snapshots hard-link the blobs and the store prune frees nothing while a link remains. A snapshot's `<ts>.sha256` manifest drops the removed lines (the original is kept beside it as `.sha256.pre-prune`). Database dumps (`backups/pg`) and every other snapshot file are untouched. The dry run prints the count and the bytes that would be freed, hard links counted once.

**Manual sweep.** `lanka archive sweep [--dry-run] [--json]` runs (or previews) the same store-wide cache sweep as the daily job, over PDFs, text, dataset source files and the extracts mirrored to the private archive (its `extract` row is the sweep's own extract eviction). A manual sweep **ignores `LANKA_ARCHIVE_AUTOPRUNE`**: that switch only gates the daily job, so `lanka archive sweep` without `--dry-run` deletes whenever the token check passes (`LANKA_ARCHIVE_GITHUB_TOKEN` set). `--dry-run` needs no token and changes nothing. Mirrored extracts are only evicted (or their `local` flags repaired) while `extract/` under the store root exists, is readable and is non-empty, the same rule as `raw/` and `text/`; otherwise the `extract` row reports `skipped: store_not_ready` and the other classes still run.

Reading back what was evicted after mirroring to the private archive needs the token ([9.7](#97-the-archive-token)).

**Rollback and re-runs.** Everything here is repeatable: the import is idempotent (a second run writes nothing), and a pruned blob can be read back from GitHub at any time (`lanka docs text`, the PDF `302`, `sources` read-through). The export file on the server (`/srv/lanka/store/tmp/archive-state-*.jsonl.gz`) is removed by the script when it ends.

### 9.12 Vector tiles: built on the server

The worker builds the vector tilesets (PMTiles under `/srv/lanka/store/tiles/`) itself. Nothing is built on the Mac and nothing is copied for tiles any more: the old procedure (`lanka tiles build` on the Mac against production through an SSH tunnel, then an upload of `tiles/`) is retired.

**How it runs.** With `LANKA_TILES_BUILD=1` (the default in `docker-compose.prod.yml`) every release train that finishes, daily or live, released or not, enqueues one `tiles` job (dedupe key `tiles:build`, priority 160, weight 2: on the server's two slots it runs alone; at most one is queued or running). The job is `lanka tiles build`: it compares each tileset's input hash (spec, the released version of every input dataset, the tippecanoe version, the export format) with the newest build in `geo.tilesets` and rebuilds only the tilesets that differ, are new or whose file is missing. A quiet day costs a few queries. The daily train makes it the nightly check as well, so a new `tiles:` block in the registry or a failed build is picked up the next night.

**Safety.**

- One build at a time: the session lock `lanka-tiles-build` covers the whole run, the job's and a hand-run `lanka tiles build`'s alike; the second is refused with "another tile build is running".
- Atomic: a build exports and runs tippecanoe in a scratch directory under `/store/tmp` (the store disk; tippecanoe's own temporary files go there too, never to the worker's 512 MB `/tmp` tmpfs), copies the result to its content-named file `tiles/<id>/<sha16>.pmtiles` (temporary file, then rename), and only then, under the `lanka-release` lock, inserts the `geo.tilesets` row that makes it current. Files are never overwritten. `serve` sees the new build within 30 s (TileJSON and tile ETags carry the sha16).
- A failed build changes nothing that is served: the previous build stays current with its file, the scratch directory is removed, the other tilesets are still built. The job then fails with the list (`tiles: 1 tileset(s) not built, their previous builds stay current: <id>: <error>; built: [...]`), is retried once after 15 minutes, and logs a `tiles_failed` event (`/v2/status/events?level=error`); a successful job logs `tiles_built`.
- Limits: tippecanoe runs with `LANKA_TIPPECANOE_THREADS=2` threads (otherwise one per host core) inside the worker's 3 CPUs and 2 GB. Measured 2026-12-18 on the Mac's copy of the data: the largest build is `osm-foot-network` (338,503 features, 149 MB of GeoJSON: 61 s with two threads, natively on the Mac; a container capped at 2 CPUs peaked at 0.21 to 0.24 GB), then `admin` (177 MB of GeoJSON, 22 to 38 s, 0.42 GB resident) and `osm-road-network` (237,794 features, 103 MB, 11 to 16 s, 0.41 to 0.48 GB). Expect the server, with two threads, to take a few minutes for a full rebuild of everything. Scratch space is the GeoJSON plus tippecanoe's temporary files, about twice the GeoJSON, under 0.5 GB for the largest.

- Missing elevation grid: when the database records the `terrain.elevation` layer but its grid file is not in the store (a rebuild that skipped the raster sources, §9.13), `dem` is not attempted: it is reported with `reason: missing_input`, naming the file, its previous build stays current, the other tilesets are still built, and the job fails like any failed build. `lanka tiles build --skip-missing-dem` leaves it out instead (§9.13).
- Free space: before each build the worker checks the free space of the store's filesystem. Below `max(2 GiB, 3 × the previous build's size)` the tileset is not built: it is reported with `reason: insufficient_disk` (`insufficient_disk: <free> MiB free …, a build needs <need> MiB`), a `tiles_insufficient_disk` error event names it with `free_bytes` and `need_bytes`, its previous build stays current, the other tilesets are still tried, and the job fails like any failed build.
- Leftover scratch: a worker stopped mid-build (a deploy) leaves its scratch directory `/store/tmp/.<pid>-<seq>-tiles_<id>`. Every tile run, after taking the build lock, removes directories of exactly that pattern older than 24 hours (nothing else in `tmp/`, never through a symlink) and lists them in `scratch_removed`.

**Retention of old builds.** A rebuild writes a new file and row and leaves the old ones (about 85 MB a day if every tileset were rebuilt daily). After every tiles job (`LANKA_TILES_PRUNE=1`, the default) the worker runs the same prune as `lanka tiles prune`: for each tileset it keeps the current build, the `LANKA_TILES_KEEP_PREVIOUS` builds before it (default 1) and every build superseded less than `LANKA_TILES_KEEP_DAYS` ago (default 7). The age counts from when a build stopped being current (the next build's `built_at`), not from when it was built. The days can be lowered but never below one day and five minutes: `/v2/tiles` and `/v2/tiles/{id}.json`, the documents that name a build's `/dl/tiles/<id>/<sha16>.pmtiles`, are sent with `max-age=300, stale-while-revalidate=86400`, so a browser or CDN may use one for that long; nginx's proxy cache keeps entries 7 days (`inactive=7d`) and may serve them stale while the API is down, which the 7-day default covers. The files themselves are `max-age=31536000, immutable` and content-named, so a cached copy never asks again. The prune runs after a job even when a tileset failed (it never touches a current build, and a full disk is when the space is needed); a failed prune does not fail the job (`prune_error` in its result, an error log). The job result carries `prune.pruned` and `prune.bytes_freed`, and the `tiles_built` event says `pruned N old build(s), X MB freed`.

Prune safety: one transaction under the `lanka-release` lock, the lock that publishing a build and `lanka dataset withdraw | restore` take, and the files are deleted before it is released. It never removes a current build; it leaves alone a build of a tileset that carries a withdrawn dataset (withdraw/restore move those); it keeps a file that any remaining `geo.tilesets` row still names, compared by resolved path (another spelling or a symlink inside `tiles/` does not hide it); and it deletes a file only when its canonical path is a regular file inside the store's canonical `tiles/` directory (a `..` path or a symlink out is reported under `refused` and left, row and file). A row whose file is already gone is removed (`file: missing`).

**Manual jobs while one is queued.** Every tile job shares one dedupe key, so only one is queued or running. `lanka jobs enqueue tiles` returns the existing job when it already does what was asked (it builds every stale tileset or a superset of the named ones, and is forced if the request is), and otherwise refuses, naming it: `not queued: tile job 812 (train, queued) builds every stale tileset, not osm-foot-network, forced; … Run this again when job 812 has finished (lanka jobs show 812), or cancel it first (lanka jobs cancel 812)`. Nothing is merged into the queued job. The worker's own enqueue after a train keeps the plain dedupe: if a narrower manual job is queued or running then, the other stale tilesets wait for the next train (the daily one at the latest).

**Same bytes as the Mac.** The worker image compiles tippecanoe 2.79.0, the version the Mac has (`tippecanoe --version`), from the pinned felt/tippecanoe release (Debian trixie ships 2.53.0); the image build fails on any other version. The version is part of every input hash, so an upgrade rebuilds every tileset once, and must change `TIPPECANOE_VERSION` and its hash in `infra/v2/Dockerfile` together. The output depends only on the arguments and the inputs, not on the thread count: two builds on one host are byte-identical. A server build and a Mac build of the same inputs hold the same tiles and the same metadata once decompressed (checked tile by tile for `osm-road-network`, 13,330 tiles), but their gzip bytes differ (Debian's zlib, Apple's zlib), so the file's sha16 differs; nothing depends on it beyond the file name, and staleness is decided by the input hash, not the file hash. Builds made before this change also lack `--temporary-directory=.` in their `generator_options` metadata; their input hashes are the same, so none is rebuilt for it.

**Operator commands** (on the server, in a one-off container of the running worker's image):

```bash
cd /opt/lanka-data-layer
infra/v2/compose.sh run --rm --no-deps -T worker tiles status --stale    # what a build would rebuild, and why (reads only)
infra/v2/compose.sh run --rm --no-deps -T worker jobs enqueue tiles      # build the stale tilesets now, through the worker
infra/v2/compose.sh run --rm --no-deps -T worker jobs enqueue tiles --tileset osm-foot-network --force   # one tileset, rebuilt
infra/v2/compose.sh run --rm --no-deps -T worker tiles build --tileset admin   # build in the foreground instead (same lock)
infra/v2/compose.sh run --rm --no-deps -T worker tiles list              # the current build of every tileset
infra/v2/compose.sh run --rm --no-deps -T worker jobs list --state failed  # a failed tiles job shows here, with its error
infra/v2/compose.sh run --rm --no-deps -T worker tiles prune --dry-run   # old builds the retention would remove, and the bytes
infra/v2/compose.sh run --rm --no-deps -T worker tiles prune --json      # remove them now (the job does this after every build)
```

A foreground `tiles build` runs in the one-off container, outside the worker's memory limit; prefer `jobs enqueue tiles`. `LANKA_TILES_BUILD=0` in `/etc/lanka/v2.env` (then `bash infra/deploy.sh main`, or recreate the worker) stops the automatic builds; nothing else changes and the tiles already built stay served. `LANKA_TILES_PRUNE=0` keeps every old build (the job then never prunes; `tiles prune` by hand still does).

### 9.13 Rebuilding a server from the archive

The archive-first principle: no permanent data lives only on a Mac or the VPS. The database's state is in the daily `state-*` releases of the private archive (`lanka archive snapshot`), and everything the store holds is either on GitHub (PDFs, text, source files, hand-placed inputs) or rebuilt from it. `infra/v2/rebuild-from-archive.sh` puts the two back together on a host that ran `bootstrap.sh`, and copies nothing from a Mac:

```bash
infra/v2/rebuild-from-archive.sh --db-url postgres://lanka:…@127.0.0.1:55432/lanka \
  --store /srv/lanka/store-new [--release state-YYYYMMDD] [--replace] [--skip STEP,...] [--plan]
```

**Before the first real rebuild.** `archive-private` has no `inputs` release yet: an operator first runs `lanka sources mirror-inputs` against it (uploads the hand-placed raster and OSM inputs). Until then rebuild with `--skip inputs`.

| Step | Command | Gives |
|---|---|---|
| restore | `lanka archive restore-snapshot` | the newest (or `--release`) `state-*` release, every part verified, into `--db-url` |
| migrate | `lanka db migrate` | migrations newer than the snapshot |
| inputs | `lanka sources fetch-inputs <store>/inputs` | the hand-placed raster and OSM inputs (release `inputs` of the private archive) |
| lookups | `lanka grid lookups` | `grid.gnd_idx` and `grid.land_mask` |
| rasters/&lt;id&gt; | `lanka ingest run <id> --force`, one step per connector whose driver is `raster` (`lanka connector list`) | the grid layers under `grids/`; `--force` because the database already records these inputs, and an identical dataset publishes as `unchanged` |
| tiles | `lanka tiles build` (with `--skip-missing-dem` when a raster step was skipped) | the vector tilesets (tippecanoe) and the `dem` raster tileset |
| portraits | `lanka civic portraits fetch --allow-partial` | the portrait images |
| analyses | `lanka ops prune-analyses --force` | deletes the stored analysis results whose files are missing (all of them, in a new store), so each is computed again on its next request |
| serve | `lanka serve rebuild` | the serving projections |
| exports | `lanka export build` | the bulk downloads under `/dl`: `datasets/`, `releases/<version>/` and `releases/latest.json`, which `lanka pull` reads |

It stops at the first step that fails and prints a table of each step and its seconds. `--plan` runs the checks (options, the binary and its subcommands, the raster sources, `--skip`) and prints the steps with their commands, then exits: nothing is restored, run or created.

`--store` must be a new or empty directory. A database `bootstrap.sh` has just migrated already has tables, so restoring into it needs `--replace`, which passes `--replace --i-understand-this-drops <name>` to `restore-snapshot`. During the restore step the caller's `DATABASE_URL` (or lanka's default) stays the "live database" that `restore-snapshot` refuses to overwrite; the steps after it run with `DATABASE_URL` and `LANKA_STORE_DIR` set to `--db-url` and `--store`. It needs `LANKA_ARCHIVE_PRIVATE_REPO`, a token that can read it (`LANKA_ARCHIVE_GITHUB_TOKEN`, or gh's own login), `pg_restore` of the server's major version, tippecanoe, the network, and a `lanka` binary (`LANKA_BIN`, else `lanka` on `PATH`, else this checkout's build). The worker image carries all of these; the host of the shared VPS has none of them, so on the VPS the script has to run where they are (not yet done there).

**Skipping.** `--skip` takes `inputs`, `lookups`, `rasters` (every raster source), `rasters/<id>` (one source), `tiles`, `portraits` and `exports`, comma-separated or repeated; restore, migrate, analyses and serve always run. A raster source whose host is down (JRC's `jeodpp.jrc.ec.europa.eu` returned 503 and timed out for an hour during the first drill) fails its own step, and the error names the source and the exact `--skip …,rasters/<id>` to run again with; ingest it later with `lanka ingest run <id> --force`. Nothing is skipped silently.

**What a partial rebuild leaves out, and why each step is safe.**

- *Rasters skipped.* The restored database still records the layers (`terrain.elevation` among them), but their files are not in the new store. When the elevation grid behind `dem` is missing, `lanka tiles build` still builds every other tileset and reports `dem` alone as failed with `reason: missing_input` (`missing_input: its elevation grid <path> is not in the store …`, saying to run `lanka ingest run copernicus-dem --force` or pass `--skip-missing-dem`); `dem` is not attempted, its previous build stays current, and the command exits non-zero, as the worker's `tiles` job fails (and is retried) like any failed build. With `--skip-missing-dem`, which the script passes only when a raster step was skipped, `dem` is left out with a warning, neither built nor failed, and the step succeeds when nothing else failed. So `--skip rasters` no longer needs `--skip tiles`.
- *Portraits of persons the snapshot does not hold.* `portraits.yaml` in the checkout can be newer than the snapshot: in the first drill 147 pins named persons an older snapshot did not have, and each failed on the `civic.person_media` foreign key. `fetch` now checks `civic.persons` first and reports such a pin as `no-person`, without downloading it; `--allow-partial` stores the others and exits 0 with a warning and the count, while any other failure (a download, a licence read, a database error) still fails. Without the flag `no-person` fails as before. The alternative, seeding the persons from the checkout before the fetch, was not taken: most persons come from the gazette appointments pipeline (`civic appointments build` and approved suggestions), not from a file a rebuild could replay, and adding rows the snapshot did not have would make the rebuilt database differ from the archived one. The missing portraits arrive with the next snapshot, or the next fetch after the persons are built.
- *Stored analyses.* The snapshot restores `analysis.results`, but the result files under the store's `analysis/` are a cache and are not archived. The engine trusts a stored row and reads its `result.json`, so such a result errors on every request, and it computes only when no row is stored. Deleting the rows (their `result_inputs` go with them) makes the next request compute the result again under the same id (the fingerprint depends only on the resolved inputs and the method); marking them instead would need a new state the engine and the API do not have. `--dry-run` lists without deleting. Because a wrong store (an unset or mistyped `LANKA_STORE_DIR` against a database whose files are elsewhere) makes every row look missing, the command refuses, deleting nothing, when the store's `analysis/` directory is missing or empty or when more than 10% of the rows would go, unless `--force`; `--dry-run` says when a real run would refuse. The script passes `--force`, as in its new store every file is missing by design, and runs the step only against `--db-url` and `--store`.

**A snapshot without GitHub.** `lanka archive snapshot --to-dir DIR` writes the same parts and `state.json` a release holds into a new or empty directory, contacts no repository, uploads and deletes nothing, and records nothing in `ops.backups` (a local copy is not an off-site backup). `lanka archive restore-snapshot --from-dir DIR` restores one with the same guards and the same size and SHA-256 checks of every part and of the whole dump, before anything is dropped; the directory is left as it is. `rebuild-from-archive.sh --snapshot-dir DIR` and `restore-drill.sh --from-archive --snapshot-dir DIR` pass it through, so a drill can run before any `state-*` release exists or on a machine that must not read the private archive.

**The drill.** `infra/v2/restore-drill.sh --from-archive [--release T] [--snapshot-dir DIR] [--skip STEP,...] [--plan]` runs the rebuild into the scratch database `lanka_drill` (refused when it already exists) and an empty `mktemp -d` store (under `LANKA_DRILL_TMP`, else `TMPDIR`), starts `lanka serve` on `127.0.0.1:8611` (`LANKA_DRILL_PORT`; refused when something already answers there), waits for `/v2/status` with curl's own `--retry --retry-connrefused --retry-delay` (at most 120 s), and checks `/v2/health` 200, `/v2/reverse?lat=6.9344&lon=79.8428` 200, one admin tile 200 (`LANKA_DRILL_TILE`), one served portrait 200 (`LANKA_DRILL_PORTRAIT`, default the first in the restored database) and `/v2/documents/gze-2656-86/si.pdf` 302 to `github.com`. A trap stops the server, drops `lanka_drill` and removes the scratch store on every exit, and the outcome is recorded with `lanka ops record-backup --kind drill`. `--skip` is passed through as above (for example `--skip rasters/jrc-flood-hazard` while JRC is down); a check that depends on a skipped step then fails, which is the point of reporting it. `--plan` prints the rebuild's steps for the drill's scratch database and creates nothing. `infra/v2/test/rebuild-from-archive-test.sh` checks the step list, the skips, the raster failure message and the drill's `--plan` with a stub `lanka` (no database, no network), under whichever bash runs it (`BASH_UNDER_TEST`).

The first full drill on the Mac mini, before these options, passed all five checks with a 471 s rebuild, but needed two test-only workarounds; per-source skips, `--allow-partial`, `--skip-missing-dem`, the analyses step and the exports step replace them.

## 10. Monitoring and alerting

The engine reports its own health at `GET /v2/status`. Two things read it: a small script on the server tells the owner on Telegram within minutes ([10.3a](#103a-telegram-alerts)), and a scheduled GitHub Actions workflow (`.github/workflows/monitor.yml`) checks production from outside and raises GitHub issues, which also covers a server that is down. Backups are monitored separately and are not part of this section.

### 10.1 What is checked, and from where

External probe (every 10 minutes from a GitHub runner, so it sees what a visitor sees, including Cloudflare, nginx and TLS):

| Check | Passes when |
|---|---|
| `web` | `GET /` is 200, the body is the web-v2 shell (`<div id="root">` and a module script) and answers in under 3 s |
| `v1` | `GET /v1/health` is 200 in under 3 s |
| `v2` | `GET /v2/health` is 200 in under 3 s |
| `status` | `GET /v2/status` is 200, a status document, `overall` is `ok` (both `degraded` and `failing` fail) and it answers in under 5 s. The component states are written into the alert text |
| `tls` | the certificate has more than 14 days left |

A transport error is retried once inside the probe. If production still serves the older `/v2/status` shape (no `components`), the probe notes that and does not fail on it, so the first deploy of this change cannot raise a false alarm.

The same script runs locally: `BASE_URL=https://lanka-data-layer.prabhavalabs.com .github/scripts/probe.sh` (needs `curl`, `jq`, `openssl`; writes `probe.json`).

### 10.2 `/v2/status` components and thresholds

`components` has one entry per row of the status page, in this order: `api`, `database`, `store`, `worker`, `archive`, `freshness`, `backups`. Each has a `state` (`ok`, `degraded`, `failing`, `unknown`), a stable `code` and numeric `params`; the UI owns the sentence for a code (so it can be translated), and `reasons[].text` is an English fallback. `unknown` means not measurable here (no blob store mounted, archive job never scheduled) and never changes an overall state. Constants live in `engine/crates/lanka-core/src/health.rs`; every row below is unit-tested.

| Component | Measured | `degraded` | `failing` |
|---|---|---|---|
| `api` | the response itself | never | never |
| `database` | `SELECT 1` round trip (2 s timeout) | latency > 500 ms (`db_slow`) | unreachable (`db_down`) |
| `store` | store directory present; free % of its volume (`statvfs`) | free < 10 % (`store_disk_high`) | directory missing (`store_unreadable`), or free < 5 % |
| `worker` | age of the last scheduler tick (60 s cadence) | > 180 s (`worker_tick_old`) | never ticked (`worker_no_leader`), or > 300 s |
| | jobs that ended `failed` in the last 24 h | ≥ 5 (`worker_jobs_failed`) | ≥ 25 |
| | age of the oldest runnable queued job | > 6 h (`worker_queue_waiting`) | > 24 h |
| `archive` | last `maintenance` job with `task = docs_archive` (daily); newest gazette; last successful incremental harvest; unarchived staging backlog (mirrored collections + allowlisted sources) | last run `failed` (`archive_failed`); no success in 36 h; a run `running` for over 6 h; newest gazette issued > 21 days ago; no successful harvest in 48 h; staging files fetched after the mirror's last successful run older than 36 h when `mirror` is not `off` (all `archive_behind`) | never (cannot take the platform down) |
| `freshness` | source states from `ops.source_freshness` | any source overdue (`freshness_overdue`) or failing (`freshness_failing`) | never |
| `backups` | `ops.backups` (shown only; `unknown` / `backups_off` when `LANKA_BACKUPS_ENABLED=0` or `false`, `backups_not_configured` when never configured) | a recorded backup older than 36 h (`backups_old`) | never |

`overall` (operator and probe view): `failing` when `database`, `store` or `worker` is failing; else `degraded` when any of those or `archive` is degraded; else `ok`. `freshness` and `backups` are shown but never change `overall`: overdue sources are normal upstream noise (see `/v2/status/sources`) and backups are monitored elsewhere. `reasons` lists one entry for every rule that fired, worst first.

`public_overall` (what a visitor would notice): `failing` only when `database` or `store` is failing; `degraded` when any component, `freshness` included, is not ok; else `ok`. A stopped worker is therefore `failing` in `overall` (an operator must act) but only `degraded` in `public_overall`.

Other sections: `database {ok, latency_ms}`, `store {ok, free_pct}`, `api {uptime_s, engine_version, git_rev}`, `freshness {oldest_overdue_source, oldest_overdue_age_s}`, `version {git_rev, data_version, engine_version}`, and `archive {collection, last_run_at, last_run_status: succeeded|no_change|failed|running, mirror: on|off|null (`off` = the last run skipped the GitHub mirror because no token is set; the archive is then judged on harvest alone and `files_mirrored` staying low is not a fault), last_success_at, added_last_run, counts, documents, newest_issued_on, latest_gazette, latest_gazette_age_days, newest_document_age_h, last_harvest_age_h, files, files_mirrored, files_pending, files_failed, staging_files, staging_bytes, cache_bytes, unarchivable_bytes, days[30]}` where each day is `added`, `no_change`, `failed` or `not_run`. Every blob in the store falls into one of three classes: **staging** (`staging_files`, `staging_bytes`: `ok` PDFs and allowlisted source artifacts not yet verified on GitHub, expected to clear within one daily cycle), **cache** (`cache_bytes`: verified blobs still local and evictable by the cache sweep, counting each unique blob once even when several rows share it), or **derived** (grids, tiles, portraits, evidence, rebuilt by command). Source artifacts whose licence the public allowlist refuses and no private archive holds yet are reported separately in `unarchivable_bytes`. Note that the 36 h staging-staleness alert compares `fetched_at` against the last successful mirror run, so a single file stuck unarchived while nightly mirror runs otherwise succeed does not degrade `archive` on its own — it only shows in `staging_files` (and `staging_bytes`). When the cache sweep is skipped (`no_token`, `store_not_ready`, or `autoprune_off`), `archive.counts.sweep_skipped` records the reason. `archive.next_run_at` is not reported: the schedule lives in the worker's environment, which the server cannot see.

Example (abridged, from the local API with the worker stopped; the worker's own queue figures are why it is failing):

```json
{ "overall": "failing", "public_overall": "degraded",
  "reasons": [ { "component": "worker", "code": "worker_tick_old", "params": { "age_s": 932237 }, "text": "worker heartbeat 932237 s old" } ],
  "generated_at": "2026-12-04T16:13:59Z",
  "components": [
    { "id": "api",       "state": "ok", "code": "api_ok", "params": { "uptime_s": 4 } },
    { "id": "database",  "state": "ok", "code": "db_ok", "params": { "latency_ms": 5.91 } },
    { "id": "store",     "state": "ok", "code": "store_ok", "params": { "free_pct": 50.2, "used_pct": 49.8 } },
    { "id": "worker",    "state": "failing", "since": "2026-11-23T21:16:42Z", "code": "worker_tick_old", "params": { "age_s": 932237 } },
    { "id": "archive",   "state": "unknown", "code": "archive_unknown", "params": {} },
    { "id": "freshness", "state": "degraded", "code": "freshness_overdue", "params": { "fresh": 3, "due": 18, "overdue": 5, "failing": 0 } },
    { "id": "backups",   "state": "ok", "code": "backups_ok", "params": { "pg_last_ok_at": "2026-12-04T12:06:13Z" } } ],
  "database": { "ok": true, "latency_ms": 5.91 }, "store": { "ok": true, "free_pct": 50.2 },
  "archive": { "last_run_status": null, "documents": 39576, "newest_issued_on": "2026-12-03", "latest_gazette_age_days": 1,
               "files": 108128, "files_mirrored": 14499, "files_failed": 3, "days": [ { "date": "2026-12-04", "status": "not_run", "added": 0 } ] },
  "freshness": { "oldest_overdue_source": "cbsl-exchange-rates", "oldest_overdue_age_s": 941620 },
  "version": { "git_rev": "unknown", "data_version": "20261123.2", "engine_version": "0.1.0" },
  "public_incidents": { "synced_at": "2026-12-04T16:13:59Z", "source": "github", "url": "https://github.com/prabhavalabs/lanka-data-layer/issues?q=label%3Aincident", "items": [] },
  "worker": { "…": "older ops fields, unchanged" }, "release": {}, "sources": {}, "incidents_open": 0, "disk": {}, "backups": {} }
```

Nothing in the body is a secret, a path, a host name or an error text. The body is built at most once per 30 s per process, so polling it is cheap.

### 10.3 How alerts arrive

1. A probe fails. Nothing happens yet (one failure is often a network blip).
2. The next probe, 10 minutes later, also fails: the workflow opens an issue titled `Incident: <failing checks> (<time> UTC)` labelled `incident` in `prabhavalabs/lanka-data-layer`, with a plain summary (what failed and why, all five checks, the run link). GitHub notifies the repository's watchers; that notification is the alert. Time to alert is 10 to 20 minutes.
3. While the incident is open the workflow comments when the set of failing checks changes, and every 6 hours as a reminder.
4. After 2 consecutive healthy probes it comments "Recovered" and closes the issue.

State between runs (consecutive failures and successes) is a one-file workflow artifact `monitor-state` (kept 2 days); if it is missing the counters start from zero. The workflow needs only `GITHUB_TOKEN` with `issues: write` and `actions: read`. GitHub delays scheduled runs: in December 2026 it ran this one every 4 to 8 hours, not every 10 minutes, so an issue can open most of a day after the fault. Also, GitHub disables schedules in a public repository after 60 days without repository activity: re-enable under Actions if that ever happens.

The website's `/status` page reads the same history from `public_incidents` inside `/v2/status` (also at `GET /v2/status/outages`): the engine fetches the `incident` issues from the unauthenticated GitHub API in the background, keeps them for 10 minutes, and on any GitHub error keeps serving the last good list with `source: "unavailable"` (a status request never waits for GitHub). Only title, state, dates, `component:<id>` labels, the first paragraph (plain text, 280 characters) and the link are passed on. It exists because the page's CSP only allows `connect-src 'self'`. `LANKA_INCIDENTS_REPO` overrides the repository (empty disables the fetch). `/v2/status/incidents` is a different thing (the engine's own `ops.incidents`); the page can merge both.

### 10.3a Telegram alerts

[`infra/alerts/alerts.py`](../../infra/alerts/alerts.py) runs on the server every 5 minutes (`lanka-alerts.timer`). It reads the public home page, `/v2/health`, `/v2/status`, `/v2/status/datasets`, `/v2/status/sources` and `/v2/status/incidents` through Cloudflare like any visitor, so it needs no database login and the engine stays free of alert delivery ([ADR 0016](adr/0016-status-apis-only.md)). Once an hour it also reads the Treasury's [list of gazettes](https://www.treasury.gov.lk/acts-gazettes-circulars), which names tax orders days before the gazette site has them. It writes one message for everything that changed: what needs attention, what is still open, what is fixed.

| Told | After | Repeated every |
|---|---|---|
| the website or `/v2/health` does not answer | 2 looks in a row (5 min) | 6 h |
| `overall` is not `ok` | 10 min | 12 h |
| a data release failed, or none ran for 27 h | at once | 12 h |
| an update of a published dataset waits for review: its public figures are frozen | 1 h | 24 h |
| a dataset that was never public waits for review | 1 h | 7 days |
| a source is `failing` (4 attempts in a row) | at once | 3 days |
| any other open incident | 30 min | 3 days |
| the daily backup is over 36 hours old | 30 min | 24 h |
| a new order that may change the vehicle tax page, until `CHECKED` in its [`model.ts`](../../web-v2/src/features/vehicle-tax/model.ts) is moved | within the hour | 3 days |

- **Install or change the bot:** `infra/alerts/install.sh` (see its first lines). The token and the chat live in `/etc/lanka/telegram.json`, root only; systemd hands them to the script as a credential. The alerts go only to the private chat that sent the setup code.
- **Look:** `journalctl -u lanka-alerts -n 20`; `python3 infra/alerts/alerts.py --dry-run` on any machine prints what would be sent.
- **Pause:** `systemctl stop lanka-alerts.timer` (back at the next boot), or `install.sh --off` for good.
- **Limit:** a server that is down cannot send. That case is the GitHub monitor's.

### 10.4 Silence, acknowledge, pause

- **Acknowledge or silence one incident:** add the label `silenced` to the open issue. The workflow stops commenting on it but still closes it on recovery. Do not close it by hand while the fault persists: the next probe would open a new issue.
- **Pause everything** (planned maintenance, a deploy window you expect to fail): set the repository variable `MONITOR_PAUSED` to `true` (Settings, Secrets and variables, Actions, Variables), and delete it afterwards. A paused monitor probes nothing and opens nothing; an already open incident stays open until the monitor runs again and sees two healthy probes.
- **Run now:** Actions, Monitor, Run workflow.
- **Mute notifications:** unwatch the repository or set the custom notification level; the issues are still recorded.

### 10.5 What the monitor cannot see

It cannot see inside the host (a full disk shows up only through `store`, which measures the blob volume), and it cannot see the v2 blue/green slot individually (it checks the public URL, which is what matters). While the whole host is down the probe fails on all five checks, which is the point of probing from outside. The host's own tooling (Asterism, fail2ban, unattended-upgrades) is complementary: Asterism sees containers, restarts and host vitals but, as far as could be established read-only, has no push channel beyond its own UI/API, so it does not replace the external probe.
