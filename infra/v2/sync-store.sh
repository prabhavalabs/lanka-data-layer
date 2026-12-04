#!/usr/bin/env bash
# infra/v2/sync-store.sh: copy to the VPS only the part of the blob store the
# server needs. Run from the owner's Mac (not on the server), after the
# database dump has been taken from the same state:
#
#   infra/v2/sync-store.sh [--dry-run] [--lean] [--host vps] [--dest /srv/lanka/store]
#
# What is sent (namespaces of lanka-store; sizes as of 2026-12-04):
#   tiles/       PMTiles served by /v2/tiles and /dl          335 MB   serve
#   grids/       the 0.001 degree grid layers, memory-mapped  1.5 GB   serve
#   evidence/    evidence sheets for every published number   698 MB   serve, worker
#   text/        extracted text of the gazettes               2.8 GB   worker (civic jobs read it;
#                                                                      the mirror step publishes it)
#   extract/     parquet extracts of ingested artifacts       250 MB   worker (re-standardise)
#   analysis/    analysis results and outputs                 1 MB     serve
#   datasets/ releases/   published downloads (when present)           serve (/dl)
#   raw/         ONLY the blobs that are not gazette PDFs: source artifacts
#                of the other datasets and the portrait images   1.7 GB serve (portraits), worker
#
# What is NOT sent:
#   raw/ blobs referenced by docs.files (the ~26 GB of gazette PDFs): they
#                live on GitHub only (ADR 0028). The list is generated from
#                the database, so it is exact.
#   inputs/      raster and OSM build inputs (3.6 GB); the grids and tiles
#                built from them are sent instead
#   tmp/, backups/, and everything else outside the namespaces above
#
# --lean also drops the raw source artifacts and sends only the portraits
# (the blobs civic.person_media points at): about 1.7 GB less. The worker
# then re-downloads an artifact when a re-standardise needs it.
#
# The copy is additive (no --delete): the worker writes to the same store.
# Re-running sends only what is new. Files end up owned by uid 10001.
#
# Needs: the local database container (lanka-v2-db) for the PDF list, rsync,
# and `ssh <host>` to work (Tailscale). Expected transfer: about 7.3 GB, or
# about 5.6 GB with --lean.
set -euo pipefail

STORE=${LANKA_STORE_DIR:-/Volumes/externalSSD/lanka-data/store}
HOST=vps
DEST=/srv/lanka/store
DB_CONTAINER=${LANKA_DB_CONTAINER:-lanka-v2-db}
DB_USER=${POSTGRES_USER:-lanka}
DB_NAME=${POSTGRES_DB:-lanka}
DRY=0
LEAN=0
NAMESPACES=(tiles grids evidence text extract analysis datasets releases)

log() { printf '[sync-store] %s\n' "$*" >&2; }
die() { log "error: $*"; exit 1; }

while [[ $# -gt 0 ]]; do
  case $1 in
    --dry-run) DRY=1; shift ;;
    --lean) LEAN=1; shift ;;
    --host) HOST=${2:?}; shift 2 ;;
    --dest) DEST=${2:?}; shift 2 ;;
    -h|--help) sed -n '2,38p' "$0"; exit 0 ;;
    *) die "unknown option $1" ;;
  esac
done

[[ -d $STORE ]] || die "store $STORE not found"
docker exec "$DB_CONTAINER" true 2>/dev/null || die "database container $DB_CONTAINER is not running (the PDF list comes from docs.files)"
psql_q() { docker exec -i "$DB_CONTAINER" psql -v ON_ERROR_STOP=1 -U "$DB_USER" -d "$DB_NAME" -Atq "$@"; }

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
export LC_ALL=C

# raw/ keys of every gazette PDF: docs.files.sha256 -> raw/ab/cd/<sha256>
psql_q -c "SELECT 'raw/' || substr(sha256, 1, 2) || '/' || substr(sha256, 3, 2) || '/' || sha256 FROM docs.files WHERE sha256 IS NOT NULL" |
  sort -u >"$work/docs-pdfs"
[[ -s $work/docs-pdfs ]] || die "docs.files lists no PDFs: refusing to guess what to exclude"

(
  cd "$STORE"
  for ns in "${NAMESPACES[@]}"; do
    [[ -d $ns ]] && find "$ns" -type f ! -name '.*'
  done
  if [[ -d raw ]]; then
    find raw -type f | sort >"$work/raw-all"
    if [[ $LEAN -eq 1 ]]; then
      psql_q -c "SELECT 'raw/' || substr(sha256, 1, 2) || '/' || substr(sha256, 3, 2) || '/' || sha256 FROM civic.person_media" |
        sort -u >"$work/raw-portraits"
      comm -12 "$work/raw-all" "$work/raw-portraits"
    else
      comm -23 "$work/raw-all" "$work/docs-pdfs"
    fi
  fi
) >"$work/files"

n_pdfs_local=$(comm -12 <(cd "$STORE" && find raw -type f 2>/dev/null | sort) "$work/docs-pdfs" | wc -l | tr -d ' ')
n=$(wc -l <"$work/files" | tr -d ' ')
bytes=$(tr '\n' '\0' <"$work/files" | (cd "$STORE" && xargs -0 stat -f %z) | awk '{s += $1} END {printf "%d", s}')
log "sending $n files, $((bytes / 1000000)) MB; leaving out $n_pdfs_local gazette PDFs (docs.files) and inputs/, tmp/"

unmirrored=$(psql_q -c "SELECT count(*) FROM docs.files WHERE status = 'ok' AND mirror_verified_at IS NULL")
if [[ $unmirrored -gt 0 ]]; then
  log "WARNING: $unmirrored gazette PDFs are not verified on GitHub yet (docs.files.mirror_verified_at is null)."
  log "         They are not sent, and the server would have no copy and no GitHub URL for them."
  log "         Finish 'lanka docs mirror' on this Mac, then take the database dump, then sync."
fi

if [[ $DRY -eq 1 ]]; then
  log "dry run: nothing copied. The first 5 files of the list:"
  head -5 "$work/files" >&2
  exit 0
fi

ssh "$HOST" "install -d -m 0755 -o 10001 -g 10001 '$DEST'"
rsync -rltDz --partial --stats --files-from="$work/files" -e ssh "$STORE/" "$HOST:$DEST/" | tail -n 18
log "fixing ownership (uid 10001)"
ssh "$HOST" "chown -R 10001:10001 '$DEST' && du -sh '$DEST'"
log "done"
