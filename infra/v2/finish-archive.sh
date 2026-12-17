#!/usr/bin/env bash
# infra/v2/finish-archive.sh: finish the archive move for production (ADR 0028
# and 0029, 07 §9.11). Run from the owner's Mac, once the gazette backfill has
# finished. It copies the "verified on GitHub" state from the Mac's database to
# the production database, then prunes the server's local copies.
#
#   infra/v2/finish-archive.sh            # preview: checks, export, copy, import DRY RUN; changes nothing
#   infra/v2/finish-archive.sh --apply    # the real run: each destructive step shows its dry run first and asks
#
# Steps (each prints what it will do before it does it):
#   1  pre-checks: the backfill is finished; no pending or unverified files;
#      the text is verified (otherwise `docs text-verify --record`, with --apply)
#   2  export the verification state from the Mac's database
#   3  copy it to the server (scp over `ssh vps`, Tailscale)
#   4  import it in a one-off container (compose.sh, worker image, the
#      production database); update only, DRY RUN first. `local` flags are
#      recomputed from the server's own store
#   5  PLACEHOLDER: the excerpt backfill for gazette search (docs.files.search_excerpt)
#   6  prune on the server, each with a dry run first: PDFs, text, source
#      files, extracts
#   7  verify: PDF URLs answer 302 to GitHub, a pruned text reads through, df
#   8  print how to switch on the server's daily archive job
#
# Options:
#   --apply               do the real thing (the default only previews)
#   --yes                 do not ask before each real step (still prints each dry run)
#   --host NAME           ssh host of the server (default vps)
#   --repo-dir DIR        checkout on the server (default /opt/lanka-data-layer)
#   --collection ID       gazette collection (default lk-gazette-extraordinary)
#   --state FILE          use this export instead of making one
#   --excerpt-cmd 'ARGS'  the lanka arguments of the excerpt backfill, run in step 5
#   --excerpts-done       the excerpt backfill already ran: allow the text prune
#   --allow-unverified    go on although some ok files are not verified on GitHub
#   --force               go on although the backfill process is still running
#   --public-url URL      public site for the 302 check (default the production site)
#
# Local environment (never printed): DATABASE_URL, LANKA_STORE_DIR and
# LANKA_REGISTRY_DIR, taken from the environment, else from the running
# archive-mirror or api process (pid files in $LANKA_RUN_DIR). LANKA_BIN is the
# lanka binary (default engine/target/release/lanka, then debug, then PATH).
#
# Needs on the server: the lanka-worker image that knows `lanka archive`
# (deploy the merge of this change first).
# Gate: a FULL run of infra/v2/verify-archive.sh (--inputs DIR, workflows and
# sample on) must exit 0 first. Exit 1 (failed), 2 (error) or 3 (partial: a
# check was skipped) means remove nothing.
set -euo pipefail

HERE=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
ROOT=$(cd "$HERE/../.." && pwd)
RUN_DIR=${LANKA_RUN_DIR:-/Volumes/externalSSD/lanka-data/run}
APPLY=0 YES=0 HOST=vps REPO=/opt/lanka-data-layer COLLECTION=lk-gazette-extraordinary
STATE='' EXCERPT_CMD='' EXCERPTS_DONE=0 ALLOW_UNVERIFIED=0 FORCE=0
PUBLIC_URL=https://lanka-data-layer.prabhavalabs.com

log() { printf '%s\n' "$*"; }
step() { printf '\n== step %s: %s\n' "$1" "$2"; }
die() { printf 'error: %s\n' "$*" >&2; exit 1; }

while [[ $# -gt 0 ]]; do
  case $1 in
    --apply) APPLY=1; shift ;;
    --yes) YES=1; shift ;;
    --host) HOST=${2:?}; shift 2 ;;
    --repo-dir) REPO=${2:?}; shift 2 ;;
    --collection) COLLECTION=${2:?}; shift 2 ;;
    --state) STATE=${2:?}; shift 2 ;;
    --excerpt-cmd) EXCERPT_CMD=${2:?}; shift 2 ;;
    --excerpts-done) EXCERPTS_DONE=1; shift ;;
    --allow-unverified) ALLOW_UNVERIFIED=1; shift ;;
    --force) FORCE=1; shift ;;
    --public-url) PUBLIC_URL=${2:?}; shift 2 ;;
    -h|--help) sed -n '2,45p' "$0"; exit 0 ;;
    *) die "unknown option $1" ;;
  esac
done

# ── local environment ─────────────────────────────────────────────────────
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
export LANKA_STORE_DIR=${LANKA_STORE_DIR:-/Volumes/externalSSD/lanka-data/store}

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
llanka() { "$LANKA" "$@"; }

# ── helpers ───────────────────────────────────────────────────────────────
confirm() {
  [[ $YES -eq 1 ]] && return 0
  [[ -t 0 ]] || die "not a terminal: pass --yes to go on without asking"
  local a; read -r -p "$1 Type 'yes' to go on: " a
  [[ $a == yes ]] || die "stopped by you"
}

# Run on the server; the words are quoted for the remote shell.
rsh() { ssh -o BatchMode=yes "$HOST" "$@"; }

# One-off container of the running worker's image: the lanka binary, the
# production database role (lanka_ingest) and the store mounted at /store.
# Secrets stay in /etc/lanka/v2.env and are never printed.
WORKER_IMAGE=''
rlanka() {
  # shellcheck disable=SC2029
  rsh "cd $(printf '%q' "$REPO") && LANKA_WORKER_IMAGE=$(printf '%q' "$WORKER_IMAGE") infra/v2/compose.sh run --rm --no-deps -T worker $(printf '%q ' "$@")"
}
indent() { printf '%s\n' "$1" | sed 's/^/  /'; }
kv() { awk -F= -v k="$2" '$1 == k {print $2}' <<<"$1"; }
server_df() { rsh "df -k /srv/lanka/store | awk 'NR==2 {print \$3 * 1024, \$4 * 1024}'"; }
gib() { awk -v b="$1" 'BEGIN {printf "%.2f GiB", b / 1073741824}'; }

log "finish-archive: $([[ $APPLY -eq 1 ]] && echo 'APPLY (real run)' || echo 'preview (nothing is changed)')"
log "  local binary: $LANKA"
log "  server: ssh $HOST, checkout $REPO"

# ── step 1: pre-checks ────────────────────────────────────────────────────
step 1 "pre-checks"
if [[ -f $RUN_DIR/archive-mirror.pid ]] && kill -0 "$(cat "$RUN_DIR/archive-mirror.pid")" 2>/dev/null; then
  if [[ $FORCE -eq 1 ]]; then log "WARNING: the backfill (pid $(cat "$RUN_DIR/archive-mirror.pid")) is still running; --force given"
  else die "the gazette backfill (pid $(cat "$RUN_DIR/archive-mirror.pid")) is still running; wait for it, or pass --force"; fi
else
  log "the backfill process is not running"
fi
S=$(llanka archive status "$COLLECTION")
log "local state:"; indent "$S"
[[ $(kv "$S" files_pending) -eq 0 ]] || die "$(kv "$S" files_pending) files are still pending or failed: finish 'lanka docs harvest --mode files' first"
if [[ $(kv "$S" files_unverified) -ne 0 ]]; then
  [[ $ALLOW_UNVERIFIED -eq 1 ]] || die "$(kv "$S" files_unverified) ok files are not verified on GitHub: finish 'lanka docs mirror', or pass --allow-unverified"
  log "WARNING: $(kv "$S" files_unverified) ok files are not verified on GitHub; they stay unverified on the server (--allow-unverified)"
fi
if [[ $(kv "$S" text_unverified) -ne 0 ]]; then
  log "$(kv "$S" text_unverified) text blobs are not verified in a month's tarball."
  if [[ $APPLY -eq 1 ]]; then
    log "running: lanka docs text-verify --record $COLLECTION (recognises the releases on GitHub; uploads nothing)"
    confirm "Record the text verification in the local database?"
    llanka docs text-verify "$COLLECTION" --record >/dev/null
    S=$(llanka archive status "$COLLECTION")
    [[ $(kv "$S" text_unverified) -eq 0 ]] || log "WARNING: $(kv "$S" text_unverified) text blobs are still unverified (month not on GitHub, or different there): they stay on the server"
  else
    log "preview: would run 'lanka docs text-verify --record $COLLECTION' with --apply"
  fi
else
  log "all text is verified"
fi

log "checking the server"
WORKER_CID=$(rsh "cd $(printf '%q' "$REPO") && infra/v2/compose.sh ps -q worker" | head -1)
[[ -n $WORKER_CID ]] || die "the worker container is not running on $HOST"
WORKER_IMAGE=$(rsh "docker inspect --format '{{.Config.Image}}' $WORKER_CID")
log "  worker image: $WORKER_IMAGE"
rlanka archive --help >/dev/null 2>&1 || die "the server's image has no 'lanka archive' command: merge and deploy this change first"
R=$(rlanka archive status "$COLLECTION")
log "server state before:"; indent "$R"
read -r USED_BEFORE AVAIL_BEFORE < <(server_df)
log "  disk of /srv/lanka/store: used $(gib "$USED_BEFORE"), free $(gib "$AVAIL_BEFORE")"
rsh "du -sh /srv/lanka/store/raw /srv/lanka/store/text /srv/lanka/store/extract 2>/dev/null" | sed 's/^/  /'

# ── step 2: export ────────────────────────────────────────────────────────
step 2 "export the verification state from the local database"
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT
if [[ -n $STATE ]]; then
  [[ -f $STATE ]] || die "$STATE not found"
  log "using $STATE"
else
  STATE=$WORK/state.jsonl.gz
  log "running: lanka archive export-state --out $STATE (read-only)"
  llanka archive export-state --out "$STATE" | sed 's/^/  /'
fi
log "  $(wc -c <"$STATE" | tr -d ' ') bytes, sha256 $(shasum -a 256 "$STATE" | cut -d' ' -f1)"

# ── step 3: copy ──────────────────────────────────────────────────────────
step 3 "copy the state to the server"
REMOTE_NAME=archive-state-$(date -u +%Y%m%dT%H%M%SZ).jsonl.gz
REMOTE_PATH=/srv/lanka/store/tmp/$REMOTE_NAME
CONTAINER_PATH=/store/tmp/$REMOTE_NAME
log "running: scp -> $HOST:$REMOTE_PATH (removed at the end)"
scp -q "$STATE" "$HOST:$REMOTE_PATH"
rsh "chmod 0644 '$REMOTE_PATH'"
trap 'rsh "rm -f ${REMOTE_PATH@Q}" >/dev/null 2>&1 || true; rm -rf "$WORK"' EXIT
L=$(shasum -a 256 "$STATE" | cut -d' ' -f1)
RS=$(rsh "sha256sum '$REMOTE_PATH'" | cut -d' ' -f1)
[[ $L == "$RS" ]] || die "the copy on the server has another sha256"
log "  copied, sha256 matches"

# ── step 4: import ────────────────────────────────────────────────────────
step 4 "import the state into the production database (update only)"
log "running on the server: lanka archive import-state --dry-run (a transaction that is rolled back)"
rlanka archive import-state "$CONTAINER_PATH" --dry-run | sed -n '/^{/q;p' | sed 's/^/  /'
if [[ $APPLY -eq 0 ]]; then
  log "preview ends here. Read the table above: 'mismatch' rows are left alone, 'missing' rows are not in production."
  log "Re-run with --apply to import for real, then prune (each destructive step shows its dry run first)."
  exit 0
fi
confirm "Import the verification state into the production database?"
log "running on the server: lanka archive import-state"
rlanka archive import-state "$CONTAINER_PATH" | sed -n '/^{/q;p' | sed 's/^/  /'
R=$(rlanka archive status "$COLLECTION")
log "server state after the import:"; indent "$R"

# ── step 5: excerpts (placeholder) ────────────────────────────────────────
step 5 "excerpt backfill for gazette search  [PLACEHOLDER]"
log "Gazette search stores a short text excerpt per file in the database (docs.files.search_excerpt,"
log "migration 0024). The excerpts are cut from the text blobs, so they MUST be backfilled on the"
log "server BEFORE the text is pruned (step 6b); after that they would have to be read back from GitHub."
if [[ -n $EXCERPT_CMD ]]; then
  log "running on the server: lanka $EXCERPT_CMD"
  confirm "Run the excerpt backfill on the server?"
  # shellcheck disable=SC2086
  rlanka $EXCERPT_CMD | tail -20 | sed 's/^/  /'
  EXCERPTS_DONE=1
elif [[ $EXCERPTS_DONE -eq 1 ]]; then
  log "--excerpts-done: taken as already run"
else
  log "NOT RUN: no --excerpt-cmd and no --excerpts-done. The text prune (6b) will be skipped."
  log "  (fill in the real command once the search change is merged and deployed:"
  log "   --excerpt-cmd 'docs <the-backfill-command> $COLLECTION')"
fi

# ── step 6: prune ─────────────────────────────────────────────────────────
prune_step() { # label, then lanka args without --dry-run
  local label=$1; shift
  log "-- $label: dry run"
  rlanka "$@" --dry-run | sed -n '/^{/q;p' | sed 's/^/  /'
  confirm "Run '$label' for real on the server?"
  log "-- $label: real"
  rlanka "$@" | sed -n '/^{/q;p' | sed 's/^/  /'
}
step 6 "prune the server's local copies (dry run first, then ask)"
prune_step "6a docs prune-local (PDFs; the server holds none, this settles the flags)" docs prune-local "$COLLECTION"
if [[ $EXCERPTS_DONE -eq 1 ]]; then
  prune_step "6b docs prune-local --text" docs prune-local "$COLLECTION" --no-pdf --text
else
  log "-- 6b docs prune-local --text: SKIPPED (the excerpt backfill, step 5, has not run). Dry run for the numbers only:"
  rlanka docs prune-local "$COLLECTION" --no-pdf --text --dry-run | sed -n '/^{/q;p' | sed 's/^/  /'
fi
prune_step "6c sources prune-local (source files verified on GitHub)" sources prune-local
prune_step "6d sources prune-extracts (extracts proven rebuildable)" sources prune-extracts

# ── step 7: verify ────────────────────────────────────────────────────────
step 7 "verify"
PORT=$(rsh "grep -E '^LANKA_SERVE_PORT=' /etc/lanka/v2.env | tail -1 | cut -d= -f2" || true)
PORT=${PORT:-8601}
SAMPLE=$(rsh "docker exec lanka-v2-db sh -c 'psql -U \"\$POSTGRES_USER\" -d \"\$POSTGRES_DB\" -Atc \"SELECT doc_id || chr(32) || lang FROM docs.files WHERE mirror_verified_at IS NOT NULL AND mirror_sha256 = sha256 ORDER BY random() LIMIT 5\"'")
BAD=0
while read -r doc lang; do
  [[ -n $doc ]] || continue
  out=$(rsh "curl -s -o /dev/null -w '%{http_code} %{redirect_url}' 'http://127.0.0.1:$PORT/v2/documents/$doc/$lang.pdf'")
  pub=$(curl -s -o /dev/null -w '%{http_code} %{redirect_url}' "$PUBLIC_URL/v2/documents/$doc/$lang.pdf" || true)
  log "  $doc/$lang.pdf  server: ${out%% *} ${out#* }"
  log "  $(printf '%*s' ${#doc} '')/$lang.pdf  public: ${pub%% *} ${pub#* }"
  [[ $out == 302\ https://github.com/* ]] || BAD=1
done <<<"$SAMPLE"
if [[ $BAD -eq 0 ]]; then log "OK: the sampled PDF URLs answer 302 to GitHub"; else log "WARNING: a sampled PDF URL did not answer 302 to github.com (see above)"; fi

PRUNED=$(rsh "docker exec lanka-v2-db sh -c 'psql -U \"\$POSTGRES_USER\" -d \"\$POSTGRES_DB\" -Atc \"SELECT doc_id || chr(32) || lang || chr(32) || text_mirror_month FROM docs.files WHERE NOT text_local AND text_mirror_verified_at IS NOT NULL ORDER BY random() LIMIT 1\"'")
if [[ -n $PRUNED ]]; then
  read -r pdoc plang pmonth <<<"$PRUNED"
  log "text read-through of a pruned file ($pdoc $plang): the engine fetches month $pmonth's tarball from GitHub, verifies it"
  rlanka docs text "$pdoc" --lang "$plang" --head 160 2>&1 | sed 's/^/  /'
  log "re-pruning that month (the read-through cached its texts)"
  rlanka docs prune-local "$COLLECTION" --no-pdf --text --month "$pmonth" | sed -n '/^{/q;p' | sed 's/^/  /'
else
  log "no text has been pruned on the server, so there is nothing to read back"
fi

read -r USED_AFTER AVAIL_AFTER < <(server_df)
log "disk of /srv/lanka/store: used $(gib "$USED_BEFORE") -> $(gib "$USED_AFTER"); free $(gib "$AVAIL_BEFORE") -> $(gib "$AVAIL_AFTER")"
log "freed on the server: $(gib $((USED_BEFORE - USED_AFTER)))"
rsh "du -sh /srv/lanka/store/raw /srv/lanka/store/text /srv/lanka/store/extract 2>/dev/null" | sed 's/^/  /'
R=$(rlanka archive status "$COLLECTION")
log "server state at the end:"; indent "$R"

# ── step 8: the daily job ─────────────────────────────────────────────────
step 8 "the server's daily archive job"
if rsh "grep -qE '^LANKA_ARCHIVE_GITHUB_TOKEN=.+' /etc/lanka/v2.env"; then
  log "LANKA_ARCHIVE_GITHUB_TOKEN is already set in /etc/lanka/v2.env: the daily job runs (01:30 UTC)."
  log "Add LANKA_ARCHIVE_AUTOPRUNE=1 there (then 'infra/v2/compose.sh up -d --no-deps --no-build worker') only when you want it to prune what it verifies."
else
  log "No archive token is set on the server, so the daily job runs but skips the GitHub mirror. To turn the mirror on, as root on $HOST:"
  log "  cd $REPO && infra/v2/set-archive-token.sh     # prompts for the token, hidden"
fi
log ""
log "done. The Mac's own SSD copies: infra/v2/prune-mac-archive.sh"
