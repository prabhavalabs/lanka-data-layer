#!/usr/bin/env bash
# infra/v2/rebuild-from-archive.sh: rebuild a server's database and blob store
# from the GitHub archive alone (the archive-first principle: no permanent
# data lives only on a Mac or the VPS). Run on a host that ran bootstrap.sh:
#
#   infra/v2/rebuild-from-archive.sh --db-url URL --store DIR [--release state-YYYYMMDD]
#                                    [--snapshot-dir DIR] [--replace] [--skip STEP,...]
#
# Steps, in order; the first that fails stops the run:
#   restore    lanka archive restore-snapshot   the newest (or --release) state-*
#              release of the private archive, verified part by part, into
#              --db-url. With --snapshot-dir, from that directory instead
#              (`lanka archive snapshot --to-dir DIR` writes one; no GitHub).
#   migrate    lanka db migrate                  migrations newer than the snapshot
#   inputs     lanka sources fetch-inputs DIR/inputs   hand-placed build inputs
#              from release `inputs` of the private archive
#   lookups    lanka grid lookups               grid.gnd_idx + grid.land_mask
#   rasters    lanka ingest run SOURCE --force   every connector whose driver is
#              `raster` (read from the registry with `lanka connector list`):
#              their grid layers into DIR/grids. --force, because the database
#              already records these inputs and would otherwise skip them; an
#              unchanged dataset publishes as `unchanged`.
#   tiles      lanka tiles build                 the vector tilesets (tippecanoe)
#   portraits  lanka civic portraits fetch       the portrait images
#   serve      lanka serve rebuild               the serving projections
#
# Then it prints a table of each step and its seconds (on stdout; everything
# else goes to stderr). Nothing is copied from a Mac or another server: the
# database comes from the snapshot, the files from GitHub and the sources'
# own hosts.
#
# --store must be a new or empty directory (it is refused otherwise): what
# it holds afterwards was rebuilt from the archive. Steps 2 to 8 run with
# DATABASE_URL=--db-url and LANKA_STORE_DIR=--store. Step 1 keeps the
# caller's DATABASE_URL (or lanka's default) as "the live database" that
# restore-snapshot refuses to overwrite.
#
# --replace restores over a database that has tables (a database bootstrap.sh
# just migrated, or an earlier attempt): it passes `--replace` and
# `--i-understand-this-drops <name of --db-url's database>` to
# restore-snapshot, which then drops and recreates that database once every
# part has verified. Without it such a database is refused.
#
# --skip leaves steps out (inputs, lookups, rasters, tiles, portraits), for a
# drill on a host without the private archive or the network; restore,
# migrate and serve always run. A skipped step shows as `skipped`.
#
# Environment:
#   LANKA_BIN                   the lanka binary (default: lanka on PATH, then
#                               engine/target/{release,debug}/lanka)
#   LANKA_ARCHIVE_PRIVATE_REPO  owner/name of the private archive (restore
#                               without --snapshot-dir, and inputs)
#   LANKA_ARCHIVE_GITHUB_TOKEN  a token that can read it (or gh's own login)
#   LANKA_REGISTRY_DIR          default: the registry/ of this checkout
#   LANKA_TIPPECANOE            tippecanoe, when not on PATH (tiles)
# On the server the worker image has all of these tools (lanka, pg_restore,
# gh, tippecanoe): see 07-operations.md section 9.12.
set -euo pipefail

HERE=$(cd "$(dirname "$0")" && pwd)
REPO=$(cd "$HERE/../.." && pwd)

log() { printf '[rebuild] %s\n' "$*" >&2; }
die() { log "error: $*"; exit 1; }
usage() { sed -n '2,57p' "$0"; }

DB_URL=""
STORE=""
RELEASE=""
SNAPSHOT_DIR=""
REPLACE=0
SKIP=""
while [[ $# -gt 0 ]]; do
  case $1 in
    --db-url) DB_URL=${2:?--db-url needs a URL}; shift 2 ;;
    --store) STORE=${2:?--store needs a directory}; shift 2 ;;
    --release) RELEASE=${2:?--release needs a tag}; shift 2 ;;
    --snapshot-dir) SNAPSHOT_DIR=${2:?--snapshot-dir needs a directory}; shift 2 ;;
    --replace) REPLACE=1; shift ;;
    --skip) SKIP=${2:?--skip needs a list}; shift 2 ;;
    -h|--help) usage; exit 0 ;;
    *) die "unknown option $1 (see --help)" ;;
  esac
done
[[ -n $DB_URL ]] || die "--db-url is required"
[[ -n $STORE ]] || die "--store is required"
[[ -z $RELEASE || $RELEASE =~ ^state-[0-9]{8}(-[0-9]+)?$ ]] || die "--release must look like state-YYYYMMDD, not $RELEASE"
if [[ -n $SNAPSHOT_DIR ]]; then
  [[ -f $SNAPSHOT_DIR/state.json ]] || die "--snapshot-dir $SNAPSHOT_DIR has no state.json"
  SNAPSHOT_DIR=$(cd "$SNAPSHOT_DIR" && pwd)
fi

# (bash 3.2 compatible: no associative arrays, no mapfile)
SKIPPABLE=" inputs lookups rasters tiles portraits "
SKIPPED=" "
if [[ -n $SKIP ]]; then
  IFS=, read -r -a want <<<"$SKIP"
  for s in "${want[@]}"; do
    [[ $SKIPPABLE == *" $s "* ]] || die "--skip: $s is not one of:$SKIPPABLE"
    SKIPPED="$SKIPPED$s "
  done
fi
skipped() { [[ $SKIPPED == *" $1 "* ]]; }

# no credentials in anything this script prints
redact() { sed -E 's#(://)[^/@]*@#\1***@#'; }
# the database --db-url names (?dbname= wins, as libpq reads it)
db_name() {
  local u=$1 q="" name
  [[ $u == *\?* ]] && q=${u#*\?}
  name=${u%%\?*}; name=${name##*/}
  local kv kvs=()
  [[ -n $q ]] && IFS='&' read -r -a kvs <<<"$q"
  for kv in ${kvs[@]+"${kvs[@]}"}; do
    if [[ $kv == dbname=* ]]; then name=${kv#dbname=}; fi
  done
  printf '%s' "$name"
}
DB_NAME=$(db_name "$DB_URL")
[[ -n $DB_NAME ]] || die "--db-url names no database"

lanka_bin() {
  if [[ -n ${LANKA_BIN:-} ]]; then echo "$LANKA_BIN"; return; fi
  if command -v lanka >/dev/null; then command -v lanka; return; fi
  for b in "$REPO/engine/target/release/lanka" "$REPO/engine/target/debug/lanka"; do
    [[ -x $b ]] && { echo "$b"; return; }
  done
  die "lanka binary not found (set LANKA_BIN)"
}
LANKA=$(lanka_bin)
[[ -x $LANKA ]] || die "LANKA_BIN $LANKA is not executable"
if [[ -z ${LANKA_REGISTRY_DIR:-} && -d $REPO/registry/schema ]]; then
  export LANKA_REGISTRY_DIR=$REPO/registry
fi

# ── preflight: the store, the tools, the subcommands ─────────────────────────
if [[ -e $STORE ]]; then
  [[ -d $STORE ]] || die "--store $STORE exists and is not a directory"
  [[ -z $(find "$STORE" -mindepth 1 -maxdepth 1 -print -quit) ]] \
    || die "--store $STORE is not empty: rebuild into a new or empty directory"
else
  mkdir -p "$STORE"
fi
STORE=$(cd "$STORE" && pwd)

need_help() { # lanka subcommand words...; fails when the binary lacks it
  "$LANKA" "$@" --help >/dev/null 2>&1 || die "$LANKA has no 'lanka $*' command: use a build of this checkout"
}
need_help archive restore-snapshot
need_help db migrate
need_help sources fetch-inputs
need_help grid lookups
need_help connector list
need_help ingest run
need_help tiles build
need_help civic portraits fetch
need_help serve rebuild
if [[ -n $SNAPSHOT_DIR ]]; then
  grep -q -- '--from-dir' <<<"$("$LANKA" archive restore-snapshot --help 2>/dev/null)" \
    || die "$LANKA's restore-snapshot has no --from-dir: use a build of this checkout"
fi
if [[ -z $SNAPSHOT_DIR ]] || ! skipped inputs; then
  [[ -n ${LANKA_ARCHIVE_PRIVATE_REPO:-} ]] || die "LANKA_ARCHIVE_PRIVATE_REPO is not set (the private archive, owner/name)"
fi
if ! skipped tiles; then
  command -v "${LANKA_TIPPECANOE:-tippecanoe}" >/dev/null || die "tippecanoe not found (install it or set LANKA_TIPPECANOE), or --skip tiles"
fi
RASTERS=()
if ! skipped rasters; then
  list=$("$LANKA" connector list) || die "lanka connector list failed"
  while IFS= read -r src; do
    [[ -n $src ]] && RASTERS+=("$src")
  done < <(printf '%s\n' "$list" | awk -F'\t' '$2 == "raster" { print $1 }')
  [[ ${#RASTERS[@]} -gt 0 ]] || die "the registry lists no connector with driver raster"
fi

log "database $(printf '%s' "$DB_URL" | redact) (database $DB_NAME)"
log "store $STORE (empty)"
log "lanka $LANKA ($("$LANKA" --version 2>/dev/null || echo unknown))"
if [[ -n $SNAPSHOT_DIR ]]; then log "snapshot from $SNAPSHOT_DIR (no GitHub)"
else log "snapshot from ${LANKA_ARCHIVE_PRIVATE_REPO} release ${RELEASE:-newest state-*}"; fi
[[ ${#RASTERS[@]} -eq 0 ]] || log "raster sources (registry): ${RASTERS[*]}"

# ── the steps ────────────────────────────────────────────────────────────────
ROWS=()
T0=$(date +%s)
table() {
  printf '%-26s %8s\n' step seconds
  local r
  for r in ${ROWS[@]+"${ROWS[@]}"}; do printf '%-26s %8s\n' "${r%%|*}" "${r#*|}"; done
  printf '%-26s %8s\n' total "$(( $(date +%s) - T0 ))"
}
# run NAME COMMAND...: the command's stdout goes to stderr, so stdout holds the table only
run() {
  local name=$1 t rc=0
  shift
  local shown
  shown=$(printf '%s ' "${@:2}" | redact)
  log "── $name: lanka $shown"
  t=$(date +%s)
  "$@" >&2 || rc=$?
  if [[ $rc -ne 0 ]]; then
    ROWS+=("$name|FAILED")
    table
    die "step $name failed (exit $rc): lanka $shown. The steps above it are done; fix the cause, then run again into a new empty --store with --replace (the database is restored again)"
  fi
  ROWS+=("$name|$(( $(date +%s) - t ))")
}
skip_row() { log "── $1: skipped (--skip)"; ROWS+=("$1|skipped"); }

# 1. restore: the caller's DATABASE_URL stays "the live database" here
restore=("$LANKA" archive restore-snapshot --db-url "$DB_URL")
[[ -n $RELEASE ]] && restore+=(--release "$RELEASE")
if [[ -n $SNAPSHOT_DIR ]]; then restore+=(--from-dir "$SNAPSHOT_DIR")
else restore+=(--github-repo "$LANKA_ARCHIVE_PRIVATE_REPO" --work-dir "$STORE/tmp"); fi
[[ $REPLACE -eq 1 ]] && restore+=(--replace --i-understand-this-drops "$DB_NAME")
run restore "${restore[@]}"

# 2. to 8. against the restored database and the new store
export DATABASE_URL=$DB_URL LANKA_STORE_DIR=$STORE
run migrate "$LANKA" db migrate
if skipped inputs; then skip_row inputs; else run inputs "$LANKA" sources fetch-inputs "$STORE/inputs"; fi
if skipped lookups; then skip_row lookups; else run lookups "$LANKA" grid lookups; fi
if skipped rasters; then skip_row rasters
else
  for src in ${RASTERS[@]+"${RASTERS[@]}"}; do run "rasters/$src" "$LANKA" ingest run "$src" --force; done
fi
if skipped tiles; then skip_row tiles; else run tiles "$LANKA" tiles build; fi
if skipped portraits; then skip_row portraits; else run portraits "$LANKA" civic portraits fetch; fi
run serve "$LANKA" serve rebuild

table
log "rebuilt $DB_NAME and $STORE from the archive in $(( $(date +%s) - T0 ))s"
