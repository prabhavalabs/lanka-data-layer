#!/usr/bin/env bash
# infra/v2/prune-mac-archive.sh: take the master copy of the gazette PDFs and
# text off the owner's SSD once GitHub holds them verified (ADR 0028 and 0029,
# 07 §9.11). Run on the Mac.
#
#   infra/v2/prune-mac-archive.sh            # dry run: counts and bytes, nothing is deleted
#   infra/v2/prune-mac-archive.sh --apply    # the real run (asks first)
#
# 1. `lanka docs prune-local` and `--text` on the Mac's store: delete only the
#    blobs whose every row is verified on GitHub (the same rule as on the server).
# 2. The backup snapshots under <data root>/backups/store/<ts>/ hard-link the
#    same blobs, so step 1 frees nothing until they are gone from the
#    snapshots too. This removes ONLY the snapshot files whose sha256 is a
#    verified mirrored PDF or text (the list comes from the database, with the
#    same rule as step 1) and nothing else. The snapshot's <ts>.sha256 manifest
#    loses the matching lines (the original is kept as <ts>.sha256.pre-prune),
#    so it still verifies.
# Never touched: database dumps (backups/pg), every other file of a snapshot,
# the files of the live store that are not verified on GitHub.
#
# Options: --apply, --yes (no question), --collection ID, --data-root DIR
# (default /Volumes/externalSSD/lanka-data), --force (backfill still running).
# Local environment as in finish-archive.sh (DATABASE_URL, LANKA_STORE_DIR,
# LANKA_BIN; taken from a running archive-mirror or api process when unset).
# Gate: a FULL run of infra/v2/verify-archive.sh (--inputs DIR, workflows and
# sample on) must exit 0 first. Exit 1 (failed), 2 (error) or 3 (partial: a
# check was skipped) means remove nothing.
set -euo pipefail

HERE=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
ROOT=$(cd "$HERE/../.." && pwd)
DATA_ROOT=${LANKA_DATA_ROOT:-/Volumes/externalSSD/lanka-data}
RUN_DIR=${LANKA_RUN_DIR:-$DATA_ROOT/run}
APPLY=0 YES=0 FORCE=0 COLLECTION=lk-gazette-extraordinary

log() { printf '%s\n' "$*"; }
die() { printf 'error: %s\n' "$*" >&2; exit 1; }

while [[ $# -gt 0 ]]; do
  case $1 in
    --apply) APPLY=1; shift ;;
    --yes) YES=1; shift ;;
    --force) FORCE=1; shift ;;
    --collection) COLLECTION=${2:?}; shift 2 ;;
    --data-root) DATA_ROOT=${2:?}; RUN_DIR=$DATA_ROOT/run; shift 2 ;;
    -h|--help) sed -n '2,27p' "$0"; exit 0 ;;
    *) die "unknown option $1" ;;
  esac
done

load_env_from_pid() {
  local pidf pid name line
  for pidf in "$RUN_DIR/archive-mirror.pid" "$RUN_DIR/api.pid"; do
    [[ -f $pidf ]] || continue
    pid=$(cat "$pidf")
    kill -0 "$pid" 2>/dev/null || continue
    for name in DATABASE_URL LANKA_STORE_DIR LANKA_REGISTRY_DIR; do
      [[ -n ${!name:-} ]] && continue
      line=$(ps eww "$pid" | tr ' ' '\n' | grep "^$name=" | head -1 || true)
      if [[ -n $line ]]; then export "$name=${line#*=}"; fi
    done
  done
}
load_env_from_pid
[[ -n ${DATABASE_URL:-} ]] || die "DATABASE_URL is not set and no running archive-mirror/api process to take it from"
STORE=${LANKA_STORE_DIR:-$DATA_ROOT/store}
export LANKA_STORE_DIR=$STORE
SNAPS=$DATA_ROOT/backups/store
[[ -d $STORE ]] || die "store $STORE not found"

LANKA=${LANKA_BIN:-}
if [[ -z $LANKA ]]; then
  for c in "$ROOT/engine/target/release/lanka" "$ROOT/engine/target/debug/lanka"; do
    [[ -x $c ]] && { LANKA=$c; break; }
  done
fi
LANKA=${LANKA:-$(command -v lanka || true)}
[[ -n $LANKA && -x $LANKA ]] || die "no lanka binary: build one (cargo build --release -p lanka-cli) or set LANKA_BIN"
"$LANKA" archive --help >/dev/null 2>&1 || die "$LANKA has no 'archive' command: rebuild it from the branch that added it"
cd "$ROOT"

confirm() {
  [[ $YES -eq 1 ]] && return 0
  [[ -t 0 ]] || die "not a terminal: pass --yes to go on without asking"
  local a; read -r -p "$1 Type 'yes' to go on: " a
  [[ $a == yes ]] || die "stopped by you"
}
gib() { awk -v b="$1" 'BEGIN {printf "%.2f GiB", b / 1073741824}'; }
used_bytes() { df -k "$STORE" | awk 'NR==2 {print $3 * 1024}'; }

log "prune-mac-archive: $([[ $APPLY -eq 1 ]] && echo 'APPLY (real run)' || echo 'dry run (nothing is deleted)')"
log "  store: $STORE"
log "  snapshots: $SNAPS"

if [[ -f $RUN_DIR/archive-mirror.pid ]] && kill -0 "$(cat "$RUN_DIR/archive-mirror.pid")" 2>/dev/null; then
  if [[ $FORCE -eq 1 ]]; then log "WARNING: the backfill is still running; --force given"
  else die "the gazette backfill (pid $(cat "$RUN_DIR/archive-mirror.pid")) is still running; wait for it, or pass --force"; fi
fi

WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT

# ── what GitHub holds verified ────────────────────────────────────────────
log ""
log "== verified on GitHub (from the database)"
"$LANKA" archive status "$COLLECTION" | sed 's/^/  /'
"$LANKA" archive prunable-keys pdf --collection "$COLLECTION" >"$WORK/keys-pdf"
"$LANKA" archive prunable-keys text --collection "$COLLECTION" >"$WORK/keys-text"
cat "$WORK/keys-pdf" "$WORK/keys-text" >"$WORK/keys"
# only well-formed content-addressed keys may ever be deleted
bad=$(grep -Evc '^(raw|text)/[0-9a-f]{2}/[0-9a-f]{2}/[0-9a-f]{64}(\.txt)?$' "$WORK/keys" || true)
[[ $bad -eq 0 ]] || die "$bad malformed keys in the list: refusing to go on"
log "  $(wc -l <"$WORK/keys-pdf" | tr -d ' ') verified PDFs, $(wc -l <"$WORK/keys-text" | tr -d ' ') verified text blobs"
[[ -s $WORK/keys ]] || die "nothing is verified on GitHub yet: nothing to prune"

# ── measure: unique inodes (hard links counted once) ──────────────────────
# measure ROOT... : files and bytes of the listed keys present under the given
# roots; a blob hard-linked from several roots is counted once.
measure() {
  local r
  for r in "$@"; do sed "s#^#$r/#" "$WORK/keys"; done |
    tr '\n' '\0' | { xargs -0 stat -f '%d:%i %z' 2>/dev/null || true; } |
    sort -u -k1,1 | awk '{n++; s += $2} END {printf "%d %d\n", n, s}'
}
SNAP_DIRS=()
if [[ -d $SNAPS ]]; then
  for d in "$SNAPS"/*/; do
    [[ -d $d && ! -L ${d%/} ]] && SNAP_DIRS+=("${d%/}")
  done
fi
log ""
log "== what would be freed"
read -r n_store b_store < <(measure "$STORE")
log "  live store: $n_store verified blobs, $(gib "$b_store")"
for d in "${SNAP_DIRS[@]}"; do
  read -r n b < <(measure "$d")
  log "  snapshot $(basename "$d"): $n verified blobs, $(gib "$b") (hard links count once in the total below)"
done
read -r n_all b_all < <(measure "$STORE" "${SNAP_DIRS[@]}")
log "  total on disk if all are removed: $n_all files, $(gib "$b_all") freed"

log ""
log "== lanka docs prune-local (live store), dry run"
"$LANKA" docs prune-local "$COLLECTION" --text --dry-run | sed -n '/^{/q;p' | sed 's/^/  /'

if [[ $APPLY -eq 0 ]]; then
  log ""
  log "dry run only. Re-run with --apply to delete: the verified blobs of the live store, then the same blobs from the snapshots."
  exit 0
fi

# ── the real run ──────────────────────────────────────────────────────────
confirm "Delete $(gib "$b_all") of verified PDFs and text from the store and ${#SNAP_DIRS[@]} snapshot(s)? GitHub is then their only copy."
before=$(used_bytes)
log ""
log "== lanka docs prune-local (live store)"
"$LANKA" docs prune-local "$COLLECTION" --text | sed -n '/^{/q;p' | sed 's/^/  /'

for d in "${SNAP_DIRS[@]}"; do
  snap=$(basename "$d")
  log ""
  log "== snapshot $snap"
  # delete exactly the listed keys, only inside this snapshot directory
  gone=0
  while IFS= read -r key; do
    f=$d/$key
    if [[ -f $f && ! -L $f ]]; then rm -f -- "$f"; gone=$((gone + 1)); fi
  done <"$WORK/keys"
  log "  removed $gone files"
  for sub in raw text; do
    [[ -d $d/$sub ]] && find "$d/$sub" -type d -empty -delete 2>/dev/null || true
  done
  man=$SNAPS/$snap.sha256
  if [[ -f $man ]]; then
    cp -p "$man" "$man.pre-prune"
    # manifest lines are '<sha256>  ./<path>'; drop the removed paths
    awk 'NR == FNR {gone["./" $0] = 1; next} !($2 in gone)' "$WORK/keys" "$man.pre-prune" >"$man.new"
    mv "$man.new" "$man"
    log "  manifest $snap.sha256: $(( $(wc -l <"$man.pre-prune") - $(wc -l <"$man") )) lines dropped (original kept as $snap.sha256.pre-prune)"
  fi
done

after=$(used_bytes)
log ""
log "== done"
log "  volume used: $(gib "$before") -> $(gib "$after"); freed $(gib $((before - after)))"
"$LANKA" archive status "$COLLECTION" | grep -E '^(files_local|text_local)=' | sed 's/^/  /'
log "  database dumps (backups/pg) were not touched."
