#!/usr/bin/env bash
# infra/v2/verify-archive.sh: the gate for every irreversible local removal of
# archived files (prune-mac-archive.sh, finish-archive.sh, a manual cleanup of
# the source inputs). It proves that GitHub holds everything first. Strictly
# read-only: the database session runs with default_transaction_read_only=on,
# GitHub is only read (plus the dispatch of the two public `verify` workflows),
# and the only thing it ever removes is its own mktemp directory.
#
#   infra/v2/verify-archive.sh                         # the Mac: local docker database
#   infra/v2/verify-archive.sh --psql vps              # on the server, from the checkout
#   infra/v2/verify-archive.sh --inputs ~/lanka-inputs --sample 500
#
# Checks (each must be 0 for exit 0; exit 1 when any is not, 2 on a usage error):
#   1 pdf         docs.files ok but not verified on GitHub (mirror_verified_at, mirror_sha256 = sha256)
#   2 text        docs.files with text (text_sha256) not verified in a month tarball
#                 (files without text_sha256, i.e. text_status none/empty/too_large, have no text to keep)
#   3 artifacts   ops.artifacts (not purged) verified neither in archive-sources nor in archive-private
#   4 extracts    ops.extracts neither proven (rebuild_verified_at) nor mirrored (mirror_verified_at,
#                 migration 0028); skipped with a notice where that column does not exist yet
#   5 inputs      --inputs DIR: files whose sha256 is missing from the private inputs.jsonl
#   6 workflows   the `verify` workflow of archive-gazettes and archive-sources, dispatched and watched
#   7 sample      --sample N verified PDFs downloaded from their public URL, plus up to 20 private assets
#
# Options: --psql local|vps, --inputs DIR, --sample N (default 200, 0 skips),
# --no-workflows, --json, -h/--help.
# Environment: LANKA_DB_CONTAINER (lanka-v2-db), LANKA_DB (lanka),
# LANKA_ARCHIVE_PRIVATE_REPO (lanka-data-layer/archive-private),
# LANKA_ARCHIVE_REPO (lanka-data-layer/archive-gazettes),
# LANKA_ARCHIVE_SOURCES_REPO (lanka-data-layer/archive-sources).
# GitHub access is gh's own login (`gh auth status`); no token is read here.
set -euo pipefail

HERE=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
MODE=local INPUTS='' SAMPLE=200 WORKFLOWS=1 JSON=0
GAZ_REPO=${LANKA_ARCHIVE_REPO:-lanka-data-layer/archive-gazettes}
SRC_REPO=${LANKA_ARCHIVE_SOURCES_REPO:-lanka-data-layer/archive-sources}
PRIVATE_REPO=${LANKA_ARCHIVE_PRIVATE_REPO:-lanka-data-layer/archive-private}
export PGOPTIONS='-c default_transaction_read_only=on'

usage() { sed -n '2,/^set -euo/p' "${BASH_SOURCE[0]}" | sed -e '$d' -e 's/^# \{0,1\}//'; }
die() { printf 'error: %s\n' "$*" >&2; exit 2; }
say() { [[ $JSON == 1 ]] || printf '%s\n' "$*" >&2; }

while [[ $# -gt 0 ]]; do
  case $1 in
    --psql) MODE=${2:-}; shift 2 || die "--psql needs local or vps" ;;
    --inputs) INPUTS=${2:-}; shift 2 || die "--inputs needs a directory" ;;
    --sample) SAMPLE=${2:-}; shift 2 || die "--sample needs a number" ;;
    --no-workflows) WORKFLOWS=0; shift ;;
    --json) JSON=1; shift ;;
    -h|--help) usage; exit 0 ;;
    *) die "unknown option: $1 (see --help)" ;;
  esac
done
[[ $SAMPLE =~ ^[0-9]+$ ]] || die "--sample must be a number"
[[ -z $INPUTS || -d $INPUTS ]] || die "--inputs: not a directory: $INPUTS"
case $MODE in
  local) PSQL=(docker exec -i -e "PGOPTIONS=$PGOPTIONS" "${LANKA_DB_CONTAINER:-lanka-v2-db}"
               psql -X -U lanka -d "${LANKA_DB:-lanka}" -At -v ON_ERROR_STOP=1) ;;
  vps) PSQL=("$HERE/compose.sh" exec -T -e "PGOPTIONS=$PGOPTIONS" db
             psql -X -U lanka -d lanka -At -v ON_ERROR_STOP=1) ;;
  *) die "--psql must be local or vps" ;;
esac
command -v gh >/dev/null || die "gh is not installed"
command -v curl >/dev/null || die "curl is not installed"

tmp=$(mktemp -d "${TMPDIR:-/tmp}/verify-archive.XXXXXX")
cleanup() { rm -rf -- "$tmp"; }
trap cleanup EXIT

q() { printf '%s\n' "$1" | "${PSQL[@]}"; }
sha256_of() {
  if command -v sha256sum >/dev/null; then sha256sum -- "$1" | cut -d' ' -f1
  else shasum -a 256 -- "$1" | cut -d' ' -f1; fi
}

# Results: one line per check in $tmp/results, "name<TAB>count<TAB>state<TAB>note".
record() { printf '%s\t%s\t%s\t%s\n' "$1" "$2" "$3" "${4//$'\t'/ }" >>"$tmp/results"; }
# count_check NAME COUNT_SQL DETAIL_SQL: a database count, with up to 10 examples.
count_check() {
  local n detail
  n=$(q "$2")
  if [[ $n == 0 ]]; then record "$1" 0 ok ""; return; fi
  detail=$(q "$3" | paste -sd ';' -)
  record "$1" "$n" fail "e.g. ${detail}"
}

# ── the database session must be read-only before anything else runs ────────
[[ $(q "SHOW default_transaction_read_only") == on ]] \
  || die "the database session is not read-only; refusing to run"
say "database: read-only session ($MODE)"

# 1 PDFs
count_check pdf \
  "SELECT count(*) FROM docs.files WHERE status = 'ok'
     AND (mirror_verified_at IS NULL OR mirror_sha256 IS DISTINCT FROM sha256)" \
  "SELECT doc_id || '/' || lang FROM docs.files WHERE status = 'ok'
     AND (mirror_verified_at IS NULL OR mirror_sha256 IS DISTINCT FROM sha256) ORDER BY 1 LIMIT 10"

# 2 text (the rule of docs::textmirror::needs_record)
count_check text \
  "SELECT count(*) FROM docs.files WHERE status = 'ok' AND text_sha256 IS NOT NULL
     AND (text_mirror_verified_at IS NULL OR text_mirror_sha256 IS DISTINCT FROM text_sha256)" \
  "SELECT doc_id || '/' || lang FROM docs.files WHERE status = 'ok' AND text_sha256 IS NOT NULL
     AND (text_mirror_verified_at IS NULL OR text_mirror_sha256 IS DISTINCT FROM text_sha256)
   ORDER BY 1 LIMIT 10"

# 3 source artifacts: verified in the public sources repo or the private one
ART_BAD="purged_at IS NULL AND NOT (mirror_verified_at IS NOT NULL
   AND mirror_sha256 = encode(sha256, 'hex')
   AND mirror_repo IN ('$SRC_REPO', '$PRIVATE_REPO'))"
count_check artifacts \
  "SELECT count(*) FROM ops.artifacts WHERE $ART_BAD" \
  "SELECT source_id || ':' || count(*) FROM ops.artifacts WHERE $ART_BAD
    GROUP BY source_id ORDER BY count(*) DESC, source_id LIMIT 10"

# 4 extracts
HAS_XMIRROR=$(q "SELECT count(*) FROM information_schema.columns WHERE table_schema = 'ops'
                   AND table_name = 'extracts' AND column_name = 'mirror_verified_at'")
if [[ $HAS_XMIRROR == 1 ]]; then
  count_check extracts \
    "SELECT count(*) FROM ops.extracts WHERE rebuild_verified_at IS NULL AND mirror_verified_at IS NULL" \
    "SELECT source_id || ':' || count(*) FROM ops.extracts
      WHERE rebuild_verified_at IS NULL AND mirror_verified_at IS NULL
      GROUP BY source_id ORDER BY count(*) DESC, source_id LIMIT 10"
else
  record extracts - skip "ops.extracts.mirror_verified_at missing (migration 0028 not applied): not checked"
fi

# 5 source inputs against the private inputs.jsonl
if [[ -n $INPUTS ]]; then
  mkdir -p "$tmp/inputs"
  note=''
  if gh release download inputs -R "$PRIVATE_REPO" -p inputs.jsonl -D "$tmp/inputs" >/dev/null 2>&1; then
    grep -oE '"sha256"[[:space:]]*:[[:space:]]*"[0-9a-fA-F]{64}"' "$tmp/inputs/inputs.jsonl" \
      | grep -oE '[0-9a-fA-F]{64}' | tr 'A-F' 'a-f' | sort -u >"$tmp/known"
  else
    : >"$tmp/known"; note="release inputs of $PRIVATE_REPO missing or unreadable; "
  fi
  : >"$tmp/missing"
  total=0
  while IFS= read -r -d '' f; do
    [[ $(basename -- "$f") == .DS_Store ]] && continue
    total=$((total + 1))
    grep -qxF -- "$(sha256_of "$f")" "$tmp/known" || printf '%s\n' "${f#"$INPUTS"/}" >>"$tmp/missing"
  done < <(find "$INPUTS" -type f -print0)
  n=$(wc -l <"$tmp/missing" | tr -d ' ')
  if [[ $n == 0 ]]; then record inputs 0 ok "${note}$total file(s) all listed"
  else record inputs "$n" fail "${note}of $total file(s); e.g. $(head -10 "$tmp/missing" | paste -sd ';' -)"; fi
else
  record inputs - skip "no --inputs DIR given"
fi

# 6 the public repositories' own verify workflows (not archive-private: metered minutes)
if [[ $WORKFLOWS == 1 ]]; then
  bad=0 notes=''
  for repo in "$GAZ_REPO" "$SRC_REPO"; do
    since=$(date -u +%Y-%m-%dT%H:%M:%SZ)
    out=$(gh workflow run verify.yml -R "$repo" 2>&1) || { bad=$((bad + 1)); notes+="$repo: dispatch failed; "; continue; }
    id=$(printf '%s\n' "$out" | grep -oE '/actions/runs/[0-9]+' | grep -oE '[0-9]+' | head -1 || true)
    tries=0
    while [[ -z $id && $tries -lt 30 ]]; do  # older gh does not print the run URL
      tries=$((tries + 1))
      id=$(gh run list -R "$repo" --workflow verify.yml --event workflow_dispatch --limit 5 \
             --json databaseId,createdAt --jq "[.[] | select(.createdAt >= \"$since\")][-1].databaseId // empty" || true)
    done
    if [[ -z $id ]]; then bad=$((bad + 1)); notes+="$repo: run not found; "; continue; fi
    say "watching $repo run $id"
    if gh run watch "$id" -R "$repo" --exit-status >"$tmp/watch.log" 2>&1; then notes+="$repo: run $id passed; "
    else bad=$((bad + 1)); notes+="$repo: run $id FAILED (gh run view $id -R $repo --log-failed); "; fi
  done
  if [[ $bad == 0 ]]; then record workflows 0 ok "$notes"; else record workflows "$bad" fail "$notes"; fi
else
  record workflows - skip "--no-workflows"
fi

# 7 spot check: download from GitHub and compare sha256 with the database
if [[ $SAMPLE -gt 0 ]]; then
  bad=0 checked=0 bads=''
  while IFS='|' read -r url want; do
    [[ -n $url ]] || continue
    checked=$((checked + 1))
    if curl -sfL --retry 2 -o "$tmp/blob" "$url" && [[ $(sha256_of "$tmp/blob") == "$want" ]]; then :
    else bad=$((bad + 1)); bads+="$url;"; fi
  done < <(q "SELECT mirror_url || '|' || mirror_sha256 FROM docs.files
               WHERE status = 'ok' AND mirror_verified_at IS NOT NULL AND mirror_sha256 = sha256
               ORDER BY random() LIMIT $SAMPLE")
  private_sql="SELECT mirror_asset_id || '|' || encode(sha256, 'hex') FROM ops.artifacts
                WHERE mirror_repo = '$PRIVATE_REPO' AND mirror_asset_id IS NOT NULL AND mirror_verified_at IS NOT NULL"
  [[ $HAS_XMIRROR == 1 ]] && private_sql+=" UNION ALL SELECT mirror_asset_id || '|' || encode(sha256, 'hex') FROM ops.extracts
                WHERE mirror_repo = '$PRIVATE_REPO' AND mirror_asset_id IS NOT NULL AND mirror_verified_at IS NOT NULL"
  pchecked=0
  while IFS='|' read -r asset want; do
    [[ -n $asset ]] || continue
    pchecked=$((pchecked + 1))
    if gh api -H 'Accept: application/octet-stream' "repos/$PRIVATE_REPO/releases/assets/$asset" >"$tmp/blob" 2>/dev/null \
       && [[ $(sha256_of "$tmp/blob") == "$want" ]]; then :
    else bad=$((bad + 1)); bads+="private asset $asset;"; fi
  done < <(q "SELECT * FROM ($private_sql) s ORDER BY random() LIMIT 20")
  note="$checked public PDF(s), $pchecked private asset(s)"
  if [[ $bad == 0 ]]; then record sample 0 ok "$note"
  else record sample "$bad" fail "$note; mismatched or unreachable: $(printf '%s' "$bads" | cut -c1-600)"; fi
else
  record sample - skip "--sample 0"
fi

# ── report ──────────────────────────────────────────────────────────────────
fails=$(awk -F'\t' '$3 == "fail"' "$tmp/results" | wc -l | tr -d ' ')
if [[ $JSON == 1 ]]; then
  awk -F'\t' -v ok="$([[ $fails == 0 ]] && echo true || echo false)" '
    function esc(s) { gsub(/\\/, "\\\\", s); gsub(/"/, "\\\"", s); return s }
    BEGIN { printf "{\"ok\":%s,\"checks\":[", ok }
    { printf "%s{\"check\":\"%s\",\"count\":%s,\"state\":\"%s\",\"note\":\"%s\"}",
        (NR > 1 ? "," : ""), $1, ($2 == "-" ? "null" : $2), $3, esc($4) }
    END { print "]}" }' "$tmp/results"
else
  printf '%-10s %8s  %-5s %s\n' CHECK COUNT STATE NOTE
  awk -F'\t' '{ printf "%-10s %8s  %-5s %s\n", $1, $2, $3, $4 }' "$tmp/results"
  if [[ $fails == 0 ]]; then echo "verdict: archive verified, local removal may proceed"
  else echo "verdict: $fails check(s) failed, do NOT remove anything local"; fi
fi
[[ $fails == 0 ]]
