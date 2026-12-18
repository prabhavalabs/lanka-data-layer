#!/usr/bin/env bash
# infra/v2/restore-drill.sh: prove the newest backups restore (07 §6).
#
#   infra/v2/restore-drill.sh            # database + store manifest
#   LANKA_DRILL_TOLERATE_DRIFT=1 infra/v2/restore-drill.sh
#
# 1. Restores the newest dump into a scratch database (lanka_drill) in the
#    database container. The live database is never touched.
# 2. Runs the engine against it: `lanka db migrate` must find the schema
#    complete, `lanka release list` must read it, and `lanka serve rebuild`
#    must rebuild the serving projections from the restored release.
# 3. Compares every table's row count with the counts taken at dump time.
#    A difference fails the drill unless LANKA_DRILL_TOLERATE_DRIFT=1 (for
#    dumps taken while the worker was writing); an empty table that had rows
#    always fails.
# 4. Re-hashes every file of the newest store snapshot against its manifest.
# 5. Drops the scratch database and records the outcome
#    (`lanka ops record-backup --kind drill`).
#
# Environment: as backup.sh, plus DATABASE_URL for the live database (the
# drill swaps its database name for lanka_drill).
#
# ── --from-archive: rebuild a whole server from the archive ──────────────────
#
#   infra/v2/restore-drill.sh --from-archive [--release state-YYYYMMDD]
#                             [--snapshot-dir DIR] [--skip STEP,...] [--plan]
#
# Proves that rebuild-from-archive.sh brings a server back from GitHub alone:
# 1. creates the scratch database lanka_drill (refused when it already
#    exists: the drill drops only what it created) and an empty store with
#    `mktemp -d` (under LANKA_DRILL_TMP, else TMPDIR, else /tmp: it needs room
#    for the grids, tiles and inputs);
# 2. runs infra/v2/rebuild-from-archive.sh --db-url <lanka_drill> --store
#    <that directory>, passing --release, --snapshot-dir (a directory from
#    `lanka archive snapshot --to-dir`, when no state-* release may be used)
#    and --skip through (e.g. --skip rasters/<id> when one source's host is
#    down; see rebuild-from-archive.sh --help for the steps), and prints its
#    table of steps and seconds;
# 3. starts `lanka serve` on 127.0.0.1:8611 (LANKA_DRILL_PORT) against them,
#    waits for /v2/status with curl's own --retry/--retry-connrefused/--retry-delay,
#    and checks: /v2/health 200; /v2/reverse?lat=6.9344&lon=79.8428 200; one
#    admin tile 200 (LANKA_DRILL_TILE, default /v2/tiles/admin/8/184/123.mvt);
#    one portrait 200 (LANKA_DRILL_PORTRAIT=<person key>, default the first
#    served portrait in the restored database); and
#    /v2/documents/gze-2656-86/si.pdf 302 to github.com;
# 4. always (trap, also on failure or Ctrl-C) stops the server, drops
#    lanka_drill and removes the scratch store, then records the outcome
#    (`lanka ops record-backup --kind drill`, in the live database).
# --plan prints the steps the rebuild would run (rebuild-from-archive.sh
# --plan) and exits: no database is created, nothing is started.
# It needs what rebuild-from-archive.sh needs (LANKA_ARCHIVE_PRIVATE_REPO and
# a token that can read it, tippecanoe, the network), plus curl and the
# database container (LANKA_DB_CONTAINER) for creating and dropping
# lanka_drill.
set -euo pipefail

FROM_ARCHIVE=0
PLAN=0
REBUILD_ARGS=()
while [[ $# -gt 0 ]]; do
  case $1 in
    --from-archive) FROM_ARCHIVE=1; shift ;;
    --release|--snapshot-dir|--skip) REBUILD_ARGS+=("$1" "${2:?$1 needs a value}"); shift 2 ;;
    --plan) PLAN=1; shift ;;
    -h|--help) awk 'NR > 1 && /^#/ { sub(/^# ?/, ""); print; next } NR > 1 { exit }' "$0"; exit 0 ;;
    *) printf '[drill] unknown option %s (see --help)\n' "$1" >&2; exit 1 ;;
  esac
done
if [[ $FROM_ARCHIVE -eq 0 && ( ${#REBUILD_ARGS[@]} -gt 0 || $PLAN -eq 1 ) ]]; then
  printf '[drill] --release, --snapshot-dir, --skip and --plan go with --from-archive\n' >&2; exit 1
fi

HERE=$(cd "$(dirname "$0")" && pwd)
REPO=$(cd "$HERE/../.." && pwd)
BACKUP_DIR=${LANKA_BACKUP_DIR:-/Volumes/externalSSD/lanka-data/backups}
DB_CONTAINER=${LANKA_DB_CONTAINER:-lanka-v2-db}
DB_USER=${POSTGRES_USER:-lanka}
LIVE_URL=${DATABASE_URL:-postgres://lanka:lanka-local-dev@127.0.0.1:55432/lanka}
DRILL_DB=lanka_drill
DRILL_URL="${LIVE_URL%/*}/$DRILL_DB"

log() { printf '[drill] %s\n' "$*" >&2; }
sha256() { if command -v sha256sum >/dev/null; then sha256sum "$@"; else shasum -a 256 "$@"; fi; }
lanka_bin() {
  if [ -n "${LANKA_BIN:-}" ]; then echo "$LANKA_BIN"; return; fi
  if command -v lanka >/dev/null; then command -v lanka; return; fi
  for b in "$REPO/engine/target/release/lanka" "$REPO/engine/target/debug/lanka"; do
    [ -x "$b" ] && { echo "$b"; return; }
  done
  echo "lanka binary not found (set LANKA_BIN)" >&2; exit 1
}
LANKA=$(lanka_bin)

failures=()
fail() { log "FAIL: $*"; failures+=("$*"); }

# ── --from-archive ───────────────────────────────────────────────────────────
from_archive() {
  local port=${LANKA_DRILL_PORT:-8611}
  local base="http://127.0.0.1:$port"
  local tile=${LANKA_DRILL_TILE:-/v2/tiles/admin/8/184/123.mvt}
  # global, not local: bash 4+ unwinds a function's locals before the EXIT
  # trap runs when `set -e` ends the script inside the function, and the
  # trap reads these under `set -u`
  created_db=0 store="" serve_pid="" outcome=failed
  local rebuild_out
  t0=$(date +%s)
  if [[ $PLAN -eq 1 ]]; then
    # the scratch names the drill would use; nothing is created
    LANKA_BIN=$LANKA "$HERE/rebuild-from-archive.sh" --plan --db-url "$DRILL_URL" \
      --store "${LANKA_DRILL_TMP:-${TMPDIR:-/tmp}}/lanka-drill.XXXXXX" ${REBUILD_ARGS[@]+"${REBUILD_ARGS[@]}"}
    exit $?
  fi
  command -v curl >/dev/null || { log "curl is not installed"; exit 1; }
  dbadmin() { docker exec -i "$DB_CONTAINER" psql -v ON_ERROR_STOP=1 -U "$DB_USER" -d postgres -Atqc "$1"; }
  dbdrill() { docker exec -i "$DB_CONTAINER" psql -v ON_ERROR_STOP=1 -U "$DB_USER" -d "$DRILL_DB" -Atqc "$1"; }

  # stops the server, drops the database and removes the store this run made
  # shellcheck disable=SC2329 # invoked by the EXIT trap
  drill_cleanup() {
    local rc=$?
    if [[ -n $serve_pid ]] && kill -0 "$serve_pid" 2>/dev/null; then
      kill "$serve_pid" 2>/dev/null || true
      wait "$serve_pid" 2>/dev/null || true
    fi
    if [[ $created_db -eq 1 ]]; then
      dbadmin "drop database if exists \"$DRILL_DB\" with (force)" >/dev/null 2>&1 \
        || log "could not drop $DRILL_DB: drop it by hand"
    fi
    case $store in
      */lanka-drill.*) rm -rf "$store" ;;
    esac
    local secs=$(( $(date +%s) - t0 ))
    if [[ $outcome == ok ]]; then
      log "drill from the archive passed in ${secs}s"
      "$LANKA" ops record-backup --kind drill --ok --detail "{\"mode\":\"from-archive\",\"seconds\":$secs}" >/dev/null 2>&1 || log "outcome not recorded"
    else
      log "drill from the archive FAILED (${#failures[@]} checks) in ${secs}s"
      "$LANKA" ops record-backup --kind drill --failed --detail "{\"mode\":\"from-archive\",\"failures\":${#failures[@]}}" >/dev/null 2>&1 || true
      [[ $rc -ne 0 ]] || rc=1
    fi
    exit "$rc"
  }
  trap drill_cleanup EXIT
  trap 'exit 130' INT TERM

  # nothing may listen on the port before our server does: only a refused
  # connection (curl exit 7) means free; an answer, a timeout or a reset
  # means another process holds it and would answer the checks instead
  local probe=0
  curl -s -o /dev/null --max-time 2 "$base/" || probe=$?
  if [[ $probe -ne 7 ]]; then
    log "something already listens on $base (curl exit $probe): set LANKA_DRILL_PORT to a free port"; exit 1
  fi
  if [[ $(dbadmin "select count(*) from pg_database where datname = '$DRILL_DB'") != 0 ]]; then
    log "database $DRILL_DB already exists (an earlier drill?): drop it by hand first; the drill drops only what it created"
    exit 1
  fi
  dbadmin "create database \"$DRILL_DB\"" >/dev/null
  created_db=1
  store=$(mktemp -d "${LANKA_DRILL_TMP:-${TMPDIR:-/tmp}}/lanka-drill.XXXXXX")
  store=$(cd "$store" && pwd)
  log "scratch database $DRILL_DB, scratch store $store"

  # 1. the rebuild; its table is its stdout
  rebuild_out=$(LANKA_BIN=$LANKA "$HERE/rebuild-from-archive.sh" --db-url "$DRILL_URL" --store "$store" ${REBUILD_ARGS[@]+"${REBUILD_ARGS[@]}"}) || {
    printf '%s\n' "$rebuild_out" | sed 's/^/[drill]   /' >&2
    fail "rebuild-from-archive.sh failed"
    exit 1
  }
  printf '%s\n' "$rebuild_out" | sed 's/^/[drill]   /' >&2

  # 2. the server against the rebuilt database and store
  DATABASE_URL=$DRILL_URL LANKA_STORE_DIR=$store "$LANKA" serve --bind "127.0.0.1:$port" >"$store/serve.log" 2>&1 &
  serve_pid=$!
  # up = /v2/status answers (it is 200 whenever the server runs, whatever the
  # data); bounded: curl retries refused connections and 5xx for at most 120 s
  if ! curl -sS -f -o /dev/null --max-time 10 --retry 60 --retry-connrefused --retry-delay 2 --retry-max-time 120 "$base/v2/status"; then
    tail -20 "$store/serve.log" | sed 's/^/[drill]   serve: /' >&2
    fail "lanka serve did not come up on $base"
    exit 1
  fi
  log "lanka serve is up on $base (pid $serve_pid)"

  # 3. the checks
  expect() { # label, expected status, path, [redirect host]
    local label=$1 want=$2 path=$3 host=${4:-} got loc
    got=$(curl -s -o /dev/null --max-time 30 -w '%{http_code} %{redirect_url}' "$base$path" || echo "000 ")
    loc=${got#* }; got=${got%% *}
    if [[ $got != "$want" ]]; then fail "$label: $path answered $got, expected $want"; return; fi
    if [[ -n $host && $loc != "https://$host/"* ]]; then fail "$label: $path redirects to '${loc}', expected https://$host/…"; return; fi
    log "ok  $label: $path $got${host:+ -> ${loc%%\?*}}"
  }
  expect health 200 /v2/health
  expect reverse 200 '/v2/reverse?lat=6.9344&lon=79.8428'
  expect tile 200 "$tile"
  local person=${LANKA_DRILL_PORTRAIT:-}
  if [[ -z $person ]]; then
    person=$(dbdrill "select person_key from civic.person_media m where role = 'portrait' and derivatives ? '256'
                       and coalesce((select s.shown from civic.media_switches s where s.rights_class = m.rights_class),
                                    m.rights_class = 'free_licence')
                     order by person_key limit 1" 2>/dev/null || true)
  fi
  if [[ -z $person ]]; then fail "portrait: the restored database serves no portrait (civic.person_media)"
  else expect portrait 200 "/v2/civic/persons/$person/portrait/256.webp"; fi
  expect document 302 /v2/documents/gze-2656-86/si.pdf github.com

  if [[ ${#failures[@]} -eq 0 ]]; then outcome=ok; fi
  exit 0
}
if [[ $FROM_ARCHIVE -eq 1 ]]; then from_archive; fi

t0=$(date +%s)

cleanup() {
  docker exec -i "$DB_CONTAINER" psql -U "$DB_USER" -d postgres -Atqc "drop database if exists \"$DRILL_DB\" with (force)" >/dev/null 2>&1 || true
}
trap cleanup EXIT

# shellcheck disable=SC2012
dump=$(ls -1 "$BACKUP_DIR"/pg/*.dump 2>/dev/null | sort | tail -1 || true)
[ -n "$dump" ] || { log "no dump in $BACKUP_DIR/pg; run infra/v2/backup.sh first"; exit 1; }
counts="${dump%.dump}.counts"
log "dump $(basename "$dump")"

# 1. restore into the scratch database
if ! "$HERE/restore.sh" pg --db "$DRILL_DB" --dump "$dump" --replace; then
  fail "restore of $(basename "$dump") failed"
else
  # 2. the engine against the restored database
  if ! DATABASE_URL=$DRILL_URL "$LANKA" db migrate >/dev/null 2>&1; then fail "lanka db migrate failed on the restored database"; fi
  if ! rel=$(DATABASE_URL=$DRILL_URL "$LANKA" release list 2>&1); then fail "lanka release list failed: $rel"; else log "releases readable ($(printf '%s\n' "$rel" | grep -c . ) lines)"; fi
  if ! out=$(DATABASE_URL=$DRILL_URL "$LANKA" serve rebuild 2>&1); then fail "lanka serve rebuild failed: $(printf '%s' "$out" | tail -1)"; else log "serving projections rebuilt"; fi

  # 3. row counts
  if [ -f "$counts" ]; then
    restored=$(docker exec -i "$DB_CONTAINER" psql -U "$DB_USER" -d "$DRILL_DB" -Atq -F ' ' <<'SQL'
select t.table_schema || '.' || t.table_name,
       (xpath('/row/c/text()', query_to_xml(format('select count(*) as c from only %I.%I', t.table_schema, t.table_name), false, true, '')))[1]::text
from information_schema.tables t
where t.table_type = 'BASE TABLE' and t.table_schema not in ('pg_catalog', 'information_schema')
order by 1;
SQL
)
    # `serve rebuild` rewrote the serving projections, so serve.* is compared before nothing: skip it.
    drift=$(awk 'NR==FNR { want[$1]=$2; next } { got[$1]=$2 }
      END {
        for (t in want) { if (t ~ /^serve\./) continue
          if (!(t in got)) print "missing " t
          else if (got[t] == 0 && want[t] > 0) print "empty " t " (had " want[t] ")"
          else if (got[t] != want[t]) print "drift " t " " want[t] " -> " got[t] }
      }' "$counts" <(printf '%s\n' "$restored") | sort)
    tables=$(grep -c . "$counts")
    if [ -z "$drift" ]; then log "row counts match in all $tables tables"
    else
      printf '%s\n' "$drift" | head -20 | sed 's/^/[drill]   /' >&2
      if grep -q -E '^(missing|empty) ' <<<"$drift"; then fail "tables missing or emptied after restore"
      elif [ "${LANKA_DRILL_TOLERATE_DRIFT:-0}" = 1 ]; then log "row counts drifted in $(printf '%s\n' "$drift" | grep -c .) tables (tolerated)"
      else fail "row counts differ in $(printf '%s\n' "$drift" | grep -c .) tables"; fi
    fi
  else
    log "no row counts beside the dump; skipping that check"
  fi
fi

# 4. store snapshot
snap=$(readlink "$BACKUP_DIR/store/latest" 2>/dev/null || true)
if [ -z "$snap" ]; then fail "no store snapshot"
elif (cd "$BACKUP_DIR/store/$snap" && sha256 -c --quiet "../$snap.sha256"); then
  log "store snapshot $snap: $(grep -c . "$BACKUP_DIR/store/$snap.sha256") files match the manifest"
else fail "store snapshot $snap does not match its manifest"; fi

# 5. outcome
secs=$(( $(date +%s) - t0 ))
if [ ${#failures[@]} -eq 0 ]; then
  log "drill passed in ${secs}s"
  "$LANKA" ops record-backup --kind drill --ok --detail "{\"dump\":\"$(basename "$dump")\",\"snapshot\":\"$snap\",\"seconds\":$secs}" >/dev/null 2>&1 || log "outcome not recorded"
else
  log "drill FAILED (${#failures[@]} checks) in ${secs}s"
  "$LANKA" ops record-backup --kind drill --failed --detail "{\"dump\":\"$(basename "$dump")\",\"failures\":${#failures[@]}}" >/dev/null 2>&1 || true
  exit 1
fi
