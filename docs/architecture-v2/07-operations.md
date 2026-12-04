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
  backup:    # profiles: [backup] · pgBackRest + restic image, run by a host systemd timer (the one timer in the system)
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
| `GET /v2/status` | one-screen summary; the monitor's main probe | `{overall: ok\|degraded\|failing, generated_at, worker:{leader, last_tick_at, tick_age_s, queue:{queued, running, oldest_queued_age_s}}, release:{data_version, cut_at, age_h, last_train:{at, outcome}}, sources:{fresh, due, overdue, failing, in_review, expected_missing, paused, never_run}, incidents_open, disk:{store_pct, pg_pct}, backups:{pg_last_ok_at, store_last_ok_at}}` |
| `GET /v2/status/sources?state=` | per-source freshness | `[{source_id, state, cadence, last_success_at, last_run:{id, status, at}, consecutive_failures, next_check_at, expected:{edition, date}}]` |
| `GET /v2/status/datasets?state=` | per-dataset currency | `[{dataset_id, dsv, published_at, vintage, stale_inputs, review_open, quality:{errors, warnings}}]` |
| `GET /v2/status/runs?since=&source=&status=&cursor=` | run history | paged run records with counts and outcome |
| `GET /v2/status/events?after=<event_id>&level=warn&limit=` | **run-event feed**: append-only, strictly increasing ids, so a poller keeps one integer of state | `[{id, at, level, kind, source_id?, dataset_id?, run_id?, job_id?, message, data}]`; `Accept: application/x-ndjson` supported |
| `GET /v2/status/incidents?open=1` | conditions that persist until resolved | `[{id, kind, subject, opened_at, last_seen_at, closed_at, detail}]` |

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
| In-process parsers | Pure-Rust parsers only (`calamine`, `csv`, `serde_json`, `quick-xml`, `osmpbf`, `zip`) with explicit caps: decompressed size ≤ 20× and ≤ 4 GB, ≤ 5 M cells per workbook, ≤ 200 MB JSON, entry count and path-traversal checks on archives. `unsafe_code = "forbid"` stays at workspace level. |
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

nginx `limit_req` zones keyed on `$binary_remote_addr`: `api` 20 r/s burst 60; `heavy` (`/v2/data`, `/v2/radius`, OGC items, grid PNG tiles) 5 r/s burst 20; `mcp` 60 r/min; `dl` connection limit 4 per IP and `limit_rate_after 50m` → `limit_rate 5m`. Responses are cacheable by construction, so the cache absorbs repeated load. `lanka serve` adds a global concurrency limit (`tower::limit`, 64 in flight) and per-route timeouts; over the limit it sheds with 503 + `Retry-After` rather than queueing.

### 5.4 Secrets

`/etc/lanka/v2.env` (root, 0600), injected by Compose `env_file`; never in the repository, images or registry. Contents: three database passwords, upstream API keys (per source, `LANKA_KEY_<SOURCE_ID>`; only the worker gets them), backup repository credentials (only the backup profile gets them). `LANKA_LLM_*` exists only in the operator's shell when running `lanka extract propose`. Rotation: database passwords by `ALTER ROLE` + env change + restart (documented runbook, twice a year); upstream keys on publisher notice. Logs never print values of `LANKA_KEY_*` (redaction layer in the HTTP client's tracing).

### 5.5 Supply chain

Exact-pinned crate versions (kept) + `Cargo.lock` committed; `cargo deny` (advisories, licences, bans) and `cargo audit` in CI; images pinned by digest; `lanka-tools` rebuilt monthly for Debian security updates (a rebuild that changes a tool version shows up as stale recipes — intended); release binaries built in CI with provenance attestation (as the npm packages already have).

## 6. Backups and recovery

| What | Tool | Schedule | Retention | Target |
|---|---|---|---|---|
| Postgres | **pgBackRest**: weekly full, daily differential, continuous WAL archive (`archive_mode = on`) → point-in-time recovery | 01:00 local | 4 fulls + their diffs/WAL | off-site SSH/SFTP repository (a Hetzner Storage Box or any SSH host the owner controls), client-side encrypted |
| Blob store (`raw/`, `extract/`, `evidence/`, `datasets/`, `releases/`, `grids/`, `tiles/`) | **restic**, same target, separate repository | 01:30 local | 7 daily, 4 weekly, 12 monthly | same |
| Registry, code, infra | git (already) | — | — | GitHub + any mirror |
| Secrets | operator's password manager | on change | — | — |

`raw/` is the irreplaceable part (documents disappear from government sites); everything else can be rebuilt from raw + extracts + code, so if the off-site quota is tight the order of sacrifice is `tiles/` → `grids/` → `datasets/`.

RPO: ≤ 5 min for Postgres (WAL archive timeout 300 s), ≤ 24 h for the store. RTO target: 2 h to a fresh VPS (`infra/v2/restore.sh`: provision → restore pgBackRest → restore restic → `lanka serve rebuild` → deploy).

**Restore drill**, quarterly, scripted (`infra/v2/restore-drill.sh`): restore the latest backup into a scratch container, run `lanka rebuild --verify` on three datasets and the conformance corpus against it, record the outcome with `lanka ops record-backup --kind drill`. `/v2/status.backups` exposes last-ok times; a stale backup becomes an incident.

### 6.1 Single-host form (built; the off-site copy above is still to come)

The data lives outside the repository, so a `git clean` or a fresh clone never touches it:

```
/Volumes/externalSSD/lanka-data/          # LANKA_BACKUP_DIR's parent; on the VPS, /srv/lanka
  store/                                   # the blob store (LANKA_STORE_DIR); <repo>/data/v2 is a symlink to it
  backups/pg/<ts>.dump                     # pg_dump -Fc, with .sha256 and .counts (exact rows per table)
  backups/store/<ts>/                      # dated snapshots, hard-linked to the previous one
  backups/store/<ts>.sha256                # manifest of every file in that snapshot
  backups/store/latest -> <ts>
```

| Script | Does |
|---|---|
| `infra/v2/backup.sh [all\|pg\|store\|verify]` | Dumps the database inside its container, where `pg_dump` matches the server, and reads the dump back before it counts. Then snapshots the store with `rsync --link-dest`, so unchanged files cost nothing and deleted or overwritten files survive in older snapshots. Only new files are hashed. Keeps 14 of each (`LANKA_KEEP`). `verify` re-checks the newest dump and every file of the newest snapshot. |
| `infra/v2/restore.sh pg --db NAME [--dump F] [--replace]` | Restores into a named database. An existing database is only dropped with `--replace`, so overwriting the live one takes its name and the flag. |
| `infra/v2/restore.sh store --to DIR [--snapshot TS]` | Copies a snapshot into an empty directory and checks it against the manifest. |
| `infra/v2/restore-drill.sh` | Restores the newest dump into `lanka_drill` and runs `lanka db migrate`, `release list` and `serve rebuild` against it. Compares every table's row count with the dump-time counts; drift fails the drill unless `LANKA_DRILL_TOLERATE_DRIFT=1`. Re-hashes the snapshot, then drops the scratch database. |

All three record their outcome with `lanka ops record-backup`. First run on this host: a 352 MB dump in 24 s and an 8.2 GB store snapshot in 83 s. The next snapshot took 1 s with 0 new files. The drill passed in 40 s, with all 658 tables matching and 1,452 files verified.

## 7. CI/CD

GitHub Actions is used for build and test only (never as the production scheduler).

| Workflow | Trigger | Does |
|---|---|---|
| `engine-ci` | PR, push | `cargo fmt --check`, `clippy -D warnings`, `cargo test --workspace` (unit, property, golden), `cargo deny`; Postgres service container for integration tests; OpenAPI diff against `spec/openapi/v2.json` |
| `registry-ci` | PR touching `registry/` | `lanka registry validate`, `lanka recipe check`, `lanka connector test` for every changed connector with fixtures, licence-computation check, DAG acyclicity |
| `conformance` | PR, nightly | corpus against PgBackend and PackBackend; OGC ETS (Features Core), DCAT SHACL, Frictionless, STAC, COG validators on a fixture release |
| `images` (a job of `deploy.yml`) | push to `main` | build `lanka`, `lanka-worker` and `lanka-tools` (linux/amd64, buildx, `type=gha` cache, cargo-chef dependency layers), push to GHCR tagged with the full and 12-character commit sha; the deploy job waits for it (9.5). SBOM and provenance attestation are still to come |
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
| `db` | 3 GB, 4 CPUs | `shared_buffers` 1 GB, `effective_cache_size` 3 GB, `maintenance_work_mem` 256 MB, `work_mem` 16 MB, 60 connections (`postgres/postgresql.prod.conf`, loaded last through `include_if_exists`) |
| `serve` / `serve-green` | 768 MB, 2 CPUs each | two run for the minute a switch overlaps |
| `worker` | 2 GB, 3 CPUs | `LANKA_WORKER_SLOTS=2` |
| `tools` | 1.5 GB, 2 CPUs | no network |

Worst case 7.3 GB (8.1 GB during a switch); typically 2 to 3 GB resident plus page cache. Nothing is compiled on the host: GitHub Actions builds the images (9.5). Only the emergency fallback `LANKA_BUILD_LOCAL=1` compiles there (`CARGO_BUILD_JOBS=3`, a few GB of RAM for the final link).

### 9.3 First deploy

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

Every merge to `main` runs `.github/workflows/deploy.yml`:

1. `test`: web tests and builds, web-v2 lint and build.
2. `engine`: `cargo fmt --check` and clippy (the engine's tests need Postgres and are not run there).
3. `images` (needs `test`, runs next to `engine`): builds `serve`, `worker` and `tools.Dockerfile` for linux/amd64 and pushes `ghcr.io/prabhavalabs/lanka`, `lanka-worker` and `lanka-tools`, each tagged with the full commit sha and its first 12 characters, with the OCI `source` label that links the package to this repository. It logs in with `GITHUB_TOKEN` (`packages: write`). Expect about 15 to 20 minutes with a cold cache (every dependency compiled) and 6 to 10 with a warm one (only the workspace crates and the runtime layers; estimates, check the first runs).
4. `deploy` (needs all three): `infra/deploy.sh main` over SSH.

Why cargo-chef: the buildx `type=gha` cache exports image layers, not `RUN --mount=type=cache` contents, so the old cache-mount trick would start cold on every runner. The Dockerfiles therefore compile the dependencies in a layer of their own (`cargo chef prepare` then `cook`); that layer is reused until `Cargo.lock` or a manifest changes. This needs no third-party cache-dance action and works the same for a local `docker build`.

`infra/deploy.sh` on the host:

1. resets the checkout to `origin/main`;
2. pulls the three images for the commit's 12-character sha, before anything else is touched (a commit without images stops here);
3. builds both web bundles in a throwaway node container and publishes `web-dist/` and `web-v2-dist/`;
4. rebuilds the v1 API and checks `/v1/health`;
5. when `/etc/lanka/v2.env` exists: installs the nginx pieces (reloading nginx only after `nginx -t` passes, restoring the old files if it fails), then `infra/v2/deploy.sh <sha>`: database up, `lanka db migrate`, new colour started and health-checked, nginx upstream switched, old colour stopped, tools and worker recreated (the worker re-queues what it was running);
6. keeps the newest 3 images of each repository.

Without the env file the v2 steps are skipped and the deploy is the v1 deploy it always was.

**Can the host pull?** A package GitHub Actions publishes to a public repository is NOT automatically public: a new organisation package starts private and only inherits repository access for signed-in users. Two ways to let the host pull; do exactly one, once, after the first `images` run has created the packages:

- Make the three packages public (nothing secret is in the images; the code is public). In the organisation, Packages, open `lanka`, `lanka-worker` and `lanka-tools` in turn, Package settings, Danger Zone, Change visibility, Public. Needs an organisation owner. The host then pulls anonymously and no token exists to rotate.
- Or keep them private and give the host a token: a classic personal access token with only `read:packages` from an account that can read the repository. Put `LANKA_GHCR_USER=<github user>` and `LANKA_GHCR_TOKEN=<token>` in `/etc/lanka/v2.env` (edit it as root; never paste the token into a shell command or a log). `infra/v2/compose.sh` then runs `docker login ghcr.io` for the deploy, with the token on stdin and a private config dir `/etc/lanka/docker`, so the host's own `/root/.docker/config.json`, which other projects here rely on, is not rewritten. The host already holds a `ghcr.io` login for other projects; if its token has `read:packages` and can see these packages the pull may work with neither step, which `docker pull ghcr.io/prabhavalabs/lanka:<sha>` shows.

**Emergency local build.** If GHCR or the `images` job is down and a deploy cannot wait: `LANKA_BUILD_LOCAL=1 bash infra/deploy.sh <ref>` builds `lanka:<sha>`, `lanka-worker:<sha>` and `lanka-tools:<sha>` on the host as before (three cargo jobs, expect a long, loud compile on a shared box), deploys them, then drops lanka's own build cache older than a week. Nothing ever selects this path automatically; the pull failure message only names it.

### 9.6 Rollback

Migrations are forward-only and compatible with the previous binary for one release, so a rollback is a redeploy of an earlier commit whose images are in GHCR (every merge to `main` pushed its own, so any recent commit qualifies; the packages keep them):

```bash
cd /opt/lanka-data-layer && bash infra/deploy.sh <sha>     # short or full sha of the commit to return to
```

This resets the checkout to that commit, pulls `ghcr.io/prabhavalabs/lanka*:<12-char sha>` (a few seconds when the host still has them), rebuilds the web bundles from it and does the blue/green switch. Commits older than the move to GHCR have no images there: use the emergency local build for those. The next merge to `main` deploys `main` again. Only the vhost is not part of this (9.4 has its own rollback). A database that must go back is a restore (section 6), not a deploy.

### 9.7 The archive token

The daily `maintenance` job (harvest, text, mirror to GitHub, optional prune) runs only while `LANKA_ARCHIVE_GITHUB_TOKEN` is set. The worker image carries `git` and `gh` for it, and commits to the archive clone under `/store/archive-gazettes` as `Lanka Data Layer archive`. The token needs write access to `lanka-data-layer/archive-gazettes` and nothing else.

```bash
infra/v2/set-archive-token.sh          # prompts, hidden; stores it in /etc/lanka/v2.env; recreates the worker
infra/v2/set-archive-token.sh --clear  # job off again
```

`LANKA_ARCHIVE_AUTOPRUNE=1` in the env file (then `infra/v2/compose.sh up -d worker`) deletes a PDF's local copy once GitHub has verified it; the server therefore never accumulates the PDFs. `LANKA_ARCHIVE_AT` (UTC, default 01:30) moves the run. The job's result is in `/v2/status` and the worker log.

### 9.8 Logs and status

| What | How |
|---|---|
| Engine, worker, tools | JSON on stdout: `infra/v2/compose.sh logs -f --tail 200 serve serve-green worker tools` (Docker json-file, 20 MB x 5 per container) |
| Database | `docker logs lanka-v2-db` (slow queries over 250 ms, checkpoints, autovacuum) |
| nginx | `/var/log/nginx/access.log` and `error.log` (the host's, shared) |
| Deploy | the GitHub Actions run log; nothing is kept on the host |
| Platform state | `curl -s http://127.0.0.1:8601/v2/status` (or `:8611`), the endpoint the owner's monitor polls |

### 9.9 Files

| File | Purpose |
|---|---|
| `infra/deploy.sh` | the whole deploy (v1 and v2) |
| `infra/v2/deploy.sh` | blue/green switch for v2 only (pulls `<tag>` from GHCR; `local` uses images built on the host) |
| `infra/v2/Dockerfile`, `infra/v2/tools.Dockerfile` | the three images (targets `serve`, `worker`; cargo-chef dependency layers) |
| `.github/workflows/deploy.yml` | test, engine lint, `images` (build and push to GHCR), deploy |
| `infra/v2/compose.sh` | `docker compose` with the right files and env file; `registry_auth` for a private package |
| `infra/v2/bootstrap.sh` | one-time server preparation, with an optional dump restore |
| `infra/v2/sync-store.sh` | Mac to server copy of the part of the store the server needs |
| `infra/v2/set-archive-token.sh` | archive job on or off |
| `infra/v2/finish-archive.sh`, `infra/v2/prune-mac-archive.sh` | copy the verified-on-GitHub state to production and prune the server; free the Mac's copies (9.11) |
| `infra/v2/docker-compose.prod.yml`, `postgres/postgresql.prod.conf` | memory and CPU limits, small PostgreSQL |
| `infra/v2/nginx/` | vhost, http-level config, locations, headers, CSP generator, and the nginx tests (`test/run.sh`, `test/vhost.sh`) |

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
| `lanka archive export-state --out F` | Writes the verification state as JSON lines (gzip when `F` ends in `.gz`): `docs.files` `mirror_*` and the text mirror columns, `docs.text_archives`, `ops.artifacts` `mirror_*`, `ops.extracts` `rebuild_*`, each with the row's hash. Read-only. |
| `lanka archive import-state F [--dry-run]` | Applies it. A row matches on its natural key (`doc_id` + `lang`, artifact id, extract id) **and** an equal hash (PDF `sha256`, `text_sha256`, artifact and extract `sha256`; an extract also needs the same `extractor_ver`); another hash is counted as a mismatch and left alone. A verification that is already as new or newer is kept (never downgraded). Rows the export lacks are never touched; rows the database lacks are never created, except missing `docs.text_archives` rows, which are inserted (an existing one with another sha256 is left alone and its files stay unverified). One transaction; `--dry-run` rolls it back, so its counts are the real run's. |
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

**Rollback and re-runs.** Everything here is repeatable: the import is idempotent (a second run writes nothing), and a pruned blob can be read back from GitHub at any time (`lanka docs text`, the PDF `302`, `sources` read-through). The export file on the server (`/srv/lanka/store/tmp/archive-state-*.jsonl.gz`) is removed by the script when it ends.
