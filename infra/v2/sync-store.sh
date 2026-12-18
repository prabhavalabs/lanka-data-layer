#!/usr/bin/env bash
# infra/v2/sync-store.sh: copy to the VPS only the part of the blob store the
# server needs. Run from the owner's Mac (not on the server), after the
# database dump has been taken from the same state:
#
# SUPERSEDED FOR PRODUCTION by infra/v2/rebuild-from-archive.sh, which
# rebuilds a server's database and store from the GitHub archive alone and
# copies nothing from a Mac (07-operations.md section 9.12). This script is
# kept for development: seeding a test server from a Mac's store.
#
#   infra/v2/sync-store.sh [--dry-run] [--lean] [--host vps] [--dest /srv/lanka/store]
#
# What is sent (namespaces of lanka-store; sizes as of 2026-12-04):
#   tiles/       PMTiles served by /v2/tiles and /dl          335 MB   serve
#   grids/       the 0.001 degree grid layers, memory-mapped  1.5 GB   serve
#   evidence/    evidence sheets for every published number   698 MB   serve, worker
#   analysis/    analysis results and outputs                 1 MB     serve
#   datasets/ releases/   published downloads (when present)           serve (/dl)
#   text/        extracted gazette text NOT yet verified on GitHub       worker
#   extract/     extracts that cannot be rebuilt from their artifacts    worker
#   raw/         ONLY blobs that are not on GitHub: source artifacts of
#                datasets whose licence does not allow publishing, source
#                artifacts not yet verified on GitHub, and the portrait
#                images (served to visitors)
#
# What is NOT sent (it lives on GitHub, or is rebuilt from what does; the
# worker reads it back on demand, verified: ADR 0028 and 0029). Every list is
# generated from the database, so it is exact:
#   raw/ blobs referenced by docs.files (the ~26 GB of gazette PDFs)    ADR 0028
#   raw/ blobs of ops.artifacts verified on GitHub (archive-sources)    ADR 0029
#   text/ blobs of which every docs.files row is verified in a month's
#                text tarball on GitHub (about 3 GB when all are verified)
#   extract/ blobs proven rebuildable from their artifacts (ops.extracts.
#                rebuild_verified_at); the worker rebuilds one when needed
#   inputs/      raster and OSM build inputs (3.6 GB); the grids and tiles
#                built from them are sent instead
#   tmp/, backups/, and everything else outside the namespaces above
#
# Nothing the website serves to visitors depends on GitHub at request time:
# `serve` reads tiles, grids, analysis, portraits and the database only.
# (A PDF the store does not hold is answered with a redirect to its GitHub
# URL, as before.)
#
# --lean also drops the remaining raw source artifacts and sends only the
# portraits (the blobs civic.person_media points at). The worker then
# re-downloads an artifact when a re-standardise needs it.
#
# The copy is additive (no --delete): the worker writes to the same store.
# Re-running sends only what is new. Files end up owned by uid 10001.
#
# Needs: the local database container (lanka-v2-db) for the lists, rsync,
# and `ssh <host>` to work (Tailscale). Expected transfer once the text,
# source files and extracts are verified on GitHub: about 3.5 GB (tiles,
# grids, evidence, portraits and the source files that cannot be published);
# before that it also sends whatever is not yet verified.
set -euo pipefail

STORE=${LANKA_STORE_DIR:-/Volumes/externalSSD/lanka-data/store}
HOST=vps
DEST=/srv/lanka/store
DB_CONTAINER=${LANKA_DB_CONTAINER:-lanka-v2-db}
DB_USER=${POSTGRES_USER:-lanka}
DB_NAME=${POSTGRES_DB:-lanka}
DRY=0
LEAN=0
NAMESPACES=(tiles grids evidence analysis datasets releases)

log() { printf '[sync-store] %s\n' "$*" >&2; }
die() { log "error: $*"; exit 1; }

while [[ $# -gt 0 ]]; do
  case $1 in
    --dry-run) DRY=1; shift ;;
    --lean) LEAN=1; shift ;;
    --host) HOST=${2:?}; shift 2 ;;
    --dest) DEST=${2:?}; shift 2 ;;
    -h|--help) sed -n '2,55p' "$0"; exit 0 ;;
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

# raw/ keys of source artifacts verified on GitHub (ADR 0029), never the
# portraits or gazette PDFs: those are handled by their own lists
psql_q -c "SELECT 'raw/' || substr(h, 1, 2) || '/' || substr(h, 3, 2) || '/' || h
             FROM (SELECT encode(sha256, 'hex') AS h FROM ops.artifacts
                    WHERE mirror_verified_at IS NOT NULL AND mirror_sha256 = encode(sha256, 'hex')) a
            WHERE NOT EXISTS (SELECT 1 FROM civic.person_media m WHERE m.sha256 = a.h)" |
  sort -u >"$work/raw-on-github"

# text/ keys whose every docs.files row is verified in a GitHub tarball of the
# scope its kind requires (ADR 0029; migration 0031: title-only text counts
# only in the private archive, never through an old public tarball)
psql_q -c "SELECT 'text/' || substr(text_sha256, 1, 2) || '/' || substr(text_sha256, 3, 2) || '/' || text_sha256 || '.txt'
             FROM docs.files f WHERE text_sha256 IS NOT NULL
              AND NOT EXISTS (SELECT 1 FROM docs.files o JOIN docs.documents od ON od.doc_id = o.doc_id
                               WHERE o.text_sha256 = f.text_sha256
                                 AND NOT (o.text_mirror_verified_at IS NOT NULL AND o.text_mirror_sha256 = o.text_sha256
                                          AND o.text_mirror_scope = docs.required_text_scope(od.kind)))" |
  sort -u >"$work/text-on-github"

# extract/ keys proven rebuildable from their artifacts (ADR 0029): the same
# conditions as `lanka sources prune-extracts`, minus the connector version
# (the worker's connector must still match, or it re-ingests)
psql_q -c "SELECT 'extract/' || substr(h, 1, 2) || '/' || substr(h, 3, 2) || '/' || h || '.parquet'
             FROM (SELECT encode(sha256, 'hex') AS h, id FROM ops.extracts e
                    WHERE rebuild_verified_at IS NOT NULL AND rebuild_extractor_ver = extractor_ver
                      AND approved_at IS NULL AND parent_id IS NULL
                      AND NOT EXISTS (SELECT 1 FROM ops.extracts c WHERE c.parent_id = e.id)
                      AND NOT EXISTS (
                        SELECT 1 FROM ops.extract_artifacts x JOIN ops.artifacts a ON a.id = x.artifact_id
                         WHERE x.extract_id = e.id AND NOT (a.local OR (a.mirror_verified_at IS NOT NULL
                               AND a.mirror_sha256 = encode(a.sha256, 'hex'))))) p" |
  sort -u >"$work/extract-rebuildable"

(
  cd "$STORE"
  for ns in "${NAMESPACES[@]}"; do
    [[ -d $ns ]] && find "$ns" -type f ! -name '.*'
  done
  # text/ and extract/: everything except what GitHub (or a rebuild) provides
  if [[ -d text ]]; then
    find text -type f ! -name '.*' | sort | comm -23 - "$work/text-on-github"
  fi
  if [[ -d extract ]]; then
    find extract -type f ! -name '.*' | sort | comm -23 - "$work/extract-rebuildable"
  fi
  if [[ -d raw ]]; then
    find raw -type f | sort >"$work/raw-all"
    if [[ $LEAN -eq 1 ]]; then
      psql_q -c "SELECT 'raw/' || substr(sha256, 1, 2) || '/' || substr(sha256, 3, 2) || '/' || sha256 FROM civic.person_media" |
        sort -u >"$work/raw-portraits"
      comm -12 "$work/raw-all" "$work/raw-portraits"
    else
      sort -u "$work/docs-pdfs" "$work/raw-on-github" >"$work/raw-excluded"
      comm -23 "$work/raw-all" "$work/raw-excluded"
    fi
  fi
) >"$work/files"

n_pdfs_local=$(comm -12 <(cd "$STORE" && find raw -type f 2>/dev/null | sort) "$work/docs-pdfs" | wc -l | tr -d ' ')
n_src_local=$(comm -12 <(cd "$STORE" && find raw -type f 2>/dev/null | sort) "$work/raw-on-github" | wc -l | tr -d ' ')
n_text_local=$(comm -12 <(cd "$STORE" && find text -type f 2>/dev/null | sort) "$work/text-on-github" | wc -l | tr -d ' ')
n_extr_local=$(comm -12 <(cd "$STORE" && find extract -type f 2>/dev/null | sort) "$work/extract-rebuildable" | wc -l | tr -d ' ')
n=$(wc -l <"$work/files" | tr -d ' ')
bytes=$(tr '\n' '\0' <"$work/files" | (cd "$STORE" && xargs -0 stat -f %z) | awk '{s += $1} END {printf "%d", s}')
log "sending $n files, $((bytes / 1000000)) MB; leaving out $n_pdfs_local gazette PDFs, $n_src_local source files and $n_text_local text blobs verified on GitHub, $n_extr_local rebuildable extracts, and inputs/, tmp/"

unmirrored=$(psql_q -c "SELECT count(*) FROM docs.files WHERE status = 'ok' AND mirror_verified_at IS NULL")
if [[ $unmirrored -gt 0 ]]; then
  log "WARNING: $unmirrored gazette PDFs are not verified on GitHub yet (docs.files.mirror_verified_at is null)."
  log "         They are not sent, and the server would have no copy and no GitHub URL for them."
  log "         Finish 'lanka docs mirror' on this Mac, then take the database dump, then sync."
fi
untext=$(psql_q -c "SELECT count(DISTINCT f.text_sha256) FROM docs.files f JOIN docs.documents d USING (doc_id)
                    WHERE f.text_sha256 IS NOT NULL
                      AND NOT (f.text_mirror_verified_at IS NOT NULL AND f.text_mirror_sha256 = f.text_sha256
                               AND f.text_mirror_scope = docs.required_text_scope(d.kind))")
if [[ $untext -gt 0 ]]; then
  log "note: $untext text blobs are not verified on GitHub yet; they are sent (title-only text counts only once verified in the private archive). 'lanka docs text-verify --record' (or the mirror) verifies them."
fi
unsrc=$(psql_q -c "SELECT count(*) FROM ops.artifacts WHERE mirror_verified_at IS NULL")
log "note: $unsrc source artifacts are not on GitHub (restricted licence or not mirrored yet); they are sent."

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
