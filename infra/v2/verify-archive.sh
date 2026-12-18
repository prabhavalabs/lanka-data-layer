#!/usr/bin/env bash
# infra/v2/verify-archive.sh: the gate for every irreversible local removal of
# archived files (prune-mac-archive.sh, finish-archive.sh, a manual cleanup of
# the source inputs). It proves that GitHub holds everything first. Strictly
# read-only: the database session runs with default_transaction_read_only=on,
# GitHub is only read (plus the dispatch of the two public `verify` workflows),
# and the only thing it ever removes is its own mktemp directory.
#
#   infra/v2/verify-archive.sh --inputs ~/lanka-inputs              # the Mac: local docker database
#   infra/v2/verify-archive.sh --psql vps --inputs DIR              # on the server, from the checkout
#   infra/v2/verify-archive.sh --inputs DIR --sample 500
#
# Only a FULL run that exits 0 permits removing anything local. Exit codes:
#   0  every check ran and every count is 0: local removal may proceed
#   1  at least one check failed: remove nothing
#   2  error: usage, the database cannot be reached or is not read-only, a query
#      failed, or anything else unexpected: remove nothing
#   3  partial: no check failed, but at least one was skipped (--no-workflows,
#      --sample 0, no --inputs): remove nothing. Skips are for diagnostics only.
#
# Checks (each must run and be 0 for exit 0):
#   1 pdf         docs.files ok but not verified on GitHub (mirror_verified_at, mirror_sha256 = sha256)
#   2 text        docs.files with text (text_sha256) not verified in a month tarball of the scope
#                 its kind requires (migration 0031): the text of a title-only kind (and of a
#                 gazette not yet classified) counts only when verified in a private tarball of
#                 archive-private; a copy in a public tarball does not count. Before 0031 no
#                 title-only text can be verified ("apply 0031 and run docs text-split --stage").
#                 (files without text_sha256, i.e. text_status none/empty/too_large, have no text to keep)
#   3 artifacts   ops.artifacts (not purged) verified neither in archive-sources nor in archive-private
#                 (a retired source's never-mirrored artifacts are not counted here: see `retired`)
#   4 extracts    ops.extracts neither mirrored (mirror_verified_at + mirror_url in archive-private,
#                 migration 0028) nor proven (rebuild_verified_at with the current extractor_ver and
#                 every linked artifact unpurged and verified on GitHub: the engine's prune rule,
#                 with "verified on GitHub" required instead of "local"). Before 0028 only the
#                 proven rule can hold, so unproven extracts fail ("apply 0028 to mirror them").
#                 A retired source's never-mirrored, unproven extracts are not counted: see `retired`.
#   5 inputs      --inputs DIR: files whose sha256 is missing from the private inputs.jsonl;
#                 an empty DIR fails (it proves nothing)
#   6 workflows   the `verify` workflow of archive-gazettes and archive-sources, dispatched on the
#                 repository's default branch and watched; a dispatched run GitHub has not listed
#                 yet is an error (exit 2: re-run the gate), never a pass
#   7 sample      --sample N verified PDFs downloaded from their public URL, plus up to 20 private
#                 assets; fails unless min(N, verified) PDFs and min(20, mirrored) assets all match
#
#   retired       information only, never blocks: artifacts and extracts of retired sources
#                 (catalog.sources.status = 'retired') that were never mirrored. The owner's policy
#                 for a source dropped from the registry is to drop its data: the engine uploads
#                 nothing new for it, so these will never be archived and are listed, not failed.
#                 Anything of a retired source that WAS mirrored is still checked by 3 and 4, and
#                 so is a retired source's artifact or extract that a source which is not retired
#                 also uses (one row per sha256: an extract or run of a live source refers to it).
#
# Options: --psql local|vps|url, --inputs DIR, --sample N (default 200; 0 skips),
# --no-workflows, --json, -h/--help.
#   --psql url   psql "$DATABASE_URL" from this machine (tests and development only)
# Environment: LANKA_DB_CONTAINER (lanka-v2-db), LANKA_DB (lanka), DATABASE_URL (--psql url),
# LANKA_ARCHIVE_PRIVATE_REPO (lanka-data-layer/archive-private),
# LANKA_ARCHIVE_REPO (lanka-data-layer/archive-gazettes),
# LANKA_ARCHIVE_SOURCES_REPO (lanka-data-layer/archive-sources).
# GitHub access is gh's own login (`gh auth status`); no token is read here.
set -Eeuo pipefail

HERE=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
MODE=local INPUTS='' SAMPLE=200 WORKFLOWS=1 JSON=0 tmp=''
GAZ_REPO=${LANKA_ARCHIVE_REPO:-lanka-data-layer/archive-gazettes}
SRC_REPO=${LANKA_ARCHIVE_SOURCES_REPO:-lanka-data-layer/archive-sources}
PRIVATE_REPO=${LANKA_ARCHIVE_PRIVATE_REPO:-lanka-data-layer/archive-private}
export PGOPTIONS='-c default_transaction_read_only=on'

usage() { sed -n '2,/^set -Eeuo/p' "${BASH_SOURCE[0]}" | sed -e '$d' -e 's/^# \{0,1\}//'; }
# die REASON: exit 2. Called inside a command substitution (qn), it leaves a
# mark so the main shell's ERR trap exits 2 without a second, misleading message.
die() {
  printf 'error: %s\n' "$*" >&2
  if [[ -n ${tmp:-} ]]; then : >"$tmp/died" || true; fi
  exit 2
}
say() { [[ $JSON == 1 ]] || printf '%s\n' "$*" >&2; }
# Anything unexpected is an error (exit 2), never a pass or a partial. Only the
# main shell reports it: a command substitution that fails (handled by the
# caller with `|| x=''` or `|| die`) must not print a stray error on the way,
# and one that already died with its reason is not reported twice.
trap '(( BASH_SUBSHELL )) || { [[ -n ${tmp:-} && -e $tmp/died ]] && exit 2; die "unexpected failure at line $LINENO"; }' ERR

while [[ $# -gt 0 ]]; do
  case $1 in
    --psql) MODE=${2:-}; shift 2 || die "--psql needs local, vps or url" ;;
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
  url) [[ -n ${DATABASE_URL:-} ]] || die "--psql url needs DATABASE_URL"
       command -v psql >/dev/null || die "psql is not installed"
       PSQL=(psql "$DATABASE_URL" -X -At -v ON_ERROR_STOP=1) ;;
  *) die "--psql must be local, vps or url" ;;
esac
command -v gh >/dev/null || die "gh is not installed"
command -v curl >/dev/null || die "curl is not installed"

tmp=$(mktemp -d "${TMPDIR:-/tmp}/verify-archive.XXXXXX")
trap 'rm -rf -- "$tmp"' EXIT

# q SQL: run one statement; a failure returns non-zero, which every caller
# turns into exit 2 (results go to a variable or a file, never a process
# substitution that would hide the failure).
q() { printf '%s\n' "$1" | "${PSQL[@]}"; }
# qf FILE WHAT SQL: the rows into FILE, or exit 2.
qf() { q "$3" >"$1" || die "query failed: $2"; }
# qn WHAT SQL: a single count, or exit 2.
qn() {
  local n
  n=$(q "$2") || die "query failed: $1"
  [[ $n =~ ^[0-9]+$ ]] || die "query returned no count: $1"
  printf '%s\n' "$n"
}
sha256_of() {
  if command -v sha256sum >/dev/null; then sha256sum -- "$1" | cut -d' ' -f1
  else shasum -a 256 -- "$1" | cut -d' ' -f1; fi
}
utc() {  # utc EPOCH: ISO 8601 UTC (GNU or BSD date)
  date -u -d "@$1" +%Y-%m-%dT%H:%M:%SZ 2>/dev/null || date -u -r "$1" +%Y-%m-%dT%H:%M:%SZ
}

# Results: one line per check in $tmp/results, "name<TAB>count<TAB>state<TAB>note".
record() {
  local note=${4//$'\t'/ }
  printf '%s\t%s\t%s\t%s\n' "$1" "$2" "$3" "${note//$'\n'/ }" >>"$tmp/results"
}
# count_check NAME COUNT_SQL DETAIL_SQL [NOTE]: a database count, with up to 10 examples.
count_check() {
  local n detail
  n=$(qn "$1" "$2")
  if [[ $n == 0 ]]; then record "$1" 0 ok "${4:-}"; return; fi
  detail=$(q "$3") || die "query failed: $1 examples"
  record "$1" "$n" fail "${4:+$4; }e.g. $(printf '%s\n' "$detail" | paste -sd ';' -)"
}

# ── the database must be reachable, then the session read-only ─────────────
if ! ro=$(q "SHOW default_transaction_read_only" 2>"$tmp/psql.err"); then
  die "cannot reach database ($MODE): $(head -1 "$tmp/psql.err")"
fi
[[ $ro == on ]] || die "the database session is not read-only; refusing to run"
say "database: read-only session ($MODE)"

# 1 PDFs
PDF_BAD="status = 'ok' AND (sha256 IS NULL OR mirror_verified_at IS NULL
   OR mirror_sha256 IS DISTINCT FROM sha256)"
count_check pdf \
  "SELECT count(*) FROM docs.files WHERE $PDF_BAD" \
  "SELECT doc_id || '/' || lang FROM docs.files WHERE $PDF_BAD ORDER BY 1 LIMIT 10"

# 2 text (the rule of docs::textmirror::needs_record and the cache sweep's guards):
# verified, current, and in the scope the kind requires; a title-only text only
# through a private tarball recorded in $PRIVATE_REPO
HAS_TSCOPE=$(qn "0031 probe" "SELECT count(*) FROM information_schema.columns WHERE table_schema = 'docs'
                 AND table_name = 'files' AND column_name = 'text_mirror_scope'")
TITLE_ONLY="d.kind IS NULL OR d.kind IN ('land_acquisition', 'land_title_settlement', 'designation_lists',
   'weekly_local', 'weekly_advertising', 'weekly_trade_marks', 'weekly_legal', 'weekly_lands', 'weekly_other')"
if [[ $HAS_TSCOPE == 1 ]]; then
  TEXT_BAD="f.status = 'ok' AND f.text_sha256 IS NOT NULL
     AND NOT coalesce(f.text_mirror_verified_at IS NOT NULL AND f.text_mirror_sha256 = f.text_sha256
       AND f.text_mirror_scope = CASE WHEN $TITLE_ONLY THEN 'private' ELSE 'public' END
       AND EXISTS (SELECT 1 FROM docs.text_archives a
                    WHERE a.month = f.text_mirror_month AND a.scope = f.text_mirror_scope
                      AND (a.scope = 'public' OR a.repo = '$PRIVATE_REPO')), false)"
  t_note=''
else
  TEXT_BAD="f.status = 'ok' AND f.text_sha256 IS NOT NULL
     AND NOT coalesce(f.text_mirror_verified_at IS NOT NULL AND f.text_mirror_sha256 = f.text_sha256
       AND NOT ($TITLE_ONLY), false)"
  t_note="migration 0031 not applied: title-only text has no private copy, apply 0031 and run docs text-split --stage"
fi
count_check text \
  "SELECT count(*) FROM docs.files f JOIN docs.documents d USING (doc_id) WHERE $TEXT_BAD" \
  "SELECT f.doc_id || '/' || f.lang FROM docs.files f JOIN docs.documents d USING (doc_id)
    WHERE $TEXT_BAD ORDER BY 1 LIMIT 10" \
  "$t_note"

# 3 source artifacts: verified in the public sources repo or the private one.
# ART_OK is NULL-safe: a NULL anywhere means not verified.
art_ok() {
  printf "coalesce(%smirror_verified_at IS NOT NULL AND %smirror_sha256 = encode(%ssha256, 'hex')
     AND coalesce(%smirror_repo, '') IN ('%s', '%s'), false)" "$1" "$1" "$1" "$1" "$SRC_REPO" "$PRIVATE_REPO"
}
# retired SOURCE_ID_EXPR: the source was dropped from the registry (no new uploads, ever)
retired() { printf "EXISTS (SELECT 1 FROM catalog.sources rs WHERE rs.id = %s AND rs.status = 'retired')" "$1"; }
# ops.artifacts and ops.extracts are one row per sha256, owned by the source that
# wrote it first. A retired owner's row that a source which is NOT retired also
# uses is live data: it counts as retired only when nothing live refers to it.
# art_live ID_EXPR: an extract or an ingestion run of a live source used the artifact
art_live() {
  printf "(EXISTS (SELECT 1 FROM ops.extract_artifacts lea JOIN ops.extracts le ON le.id = lea.extract_id
                   WHERE lea.artifact_id = %s AND NOT %s)
     OR EXISTS (SELECT 1 FROM ops.run_artifacts lra JOIN ops.ingestion_runs lr ON lr.id = lra.run_id
                 WHERE lra.artifact_id = %s AND NOT %s))" "$1" "$(retired le.source_id)" "$1" "$(retired lr.source_id)"
}
# x_live ID_EXPR: an ingestion run of a live source produced or reused the extract
x_live() {
  printf "EXISTS (SELECT 1 FROM ops.run_extracts lrx JOIN ops.ingestion_runs lr ON lr.id = lrx.run_id
                  WHERE lrx.extract_id = %s AND NOT %s)" "$1" "$(retired lr.source_id)"
}
ART_RETIRED="purged_at IS NULL AND mirror_verified_at IS NULL AND $(retired ops.artifacts.source_id)
   AND NOT $(art_live ops.artifacts.id)"
ART_BAD="purged_at IS NULL AND NOT $(art_ok '') AND NOT ($ART_RETIRED)"
count_check artifacts \
  "SELECT count(*) FROM ops.artifacts WHERE $ART_BAD" \
  "SELECT source_id || ':' || count(*) FROM ops.artifacts WHERE $ART_BAD
    GROUP BY source_id ORDER BY count(*) DESC, source_id LIMIT 10"

# 4 extracts: lanka-ingest srcarchive::extracts (Meta::proven, Meta::is_mirrored, prune)
HAS_XMIRROR=$(qn "0028 probe" "SELECT count(*) FROM information_schema.columns WHERE table_schema = 'ops'
                   AND table_name = 'extracts' AND column_name = 'mirror_verified_at'")
X_PROVEN="e.rebuild_verified_at IS NOT NULL AND e.rebuild_extractor_ver IS NOT NULL
   AND e.rebuild_extractor_ver = e.extractor_ver
   AND NOT EXISTS (SELECT 1 FROM ops.extract_artifacts x JOIN ops.artifacts a ON a.id = x.artifact_id
                    WHERE x.extract_id = e.id AND (a.purged_at IS NOT NULL OR NOT $(art_ok a.)))"
if [[ $HAS_XMIRROR == 1 ]]; then
  X_MIRRORED="e.mirror_verified_at IS NOT NULL AND e.mirror_url IS NOT NULL
     AND coalesce(e.mirror_repo, '') = '$PRIVATE_REPO'"
  X_RETIRED="NOT coalesce(($X_MIRRORED) OR ($X_PROVEN), false)
     AND e.mirror_verified_at IS NULL AND $(retired e.source_id) AND NOT $(x_live e.id)"
  X_BAD="NOT coalesce(($X_MIRRORED) OR ($X_PROVEN), false) AND NOT ($X_RETIRED)"
  x_note=''
else
  X_RETIRED="NOT coalesce(($X_PROVEN), false) AND $(retired e.source_id) AND NOT $(x_live e.id)"
  X_BAD="NOT coalesce(($X_PROVEN), false) AND NOT ($X_RETIRED)"
  x_note="migration 0028 not applied: only rebuild proofs count, apply 0028 to mirror them"
fi
count_check extracts \
  "SELECT count(*) FROM ops.extracts e WHERE $X_BAD" \
  "SELECT e.source_id || ':' || count(*) FROM ops.extracts e WHERE $X_BAD
    GROUP BY e.source_id ORDER BY count(*) DESC, e.source_id LIMIT 10" \
  "$x_note"

# retired sources: listed, never failed (the owner's policy drops their data)
ret_art=$(qn "retired artifacts" "SELECT count(*) FROM ops.artifacts WHERE $ART_RETIRED")
ret_x=$(qn "retired extracts" "SELECT count(*) FROM ops.extracts e WHERE $X_RETIRED")
ret_note="retired, not archived: $((ret_art + ret_x)) ($ret_art artifact(s), $ret_x extract(s); retired sources are dropped by policy: purged, not mirrored)"
if [[ $((ret_art + ret_x)) != 0 ]]; then
  detail=$(q "SELECT source_id || ':' || count(*) FROM (
                SELECT source_id FROM ops.artifacts WHERE $ART_RETIRED
                UNION ALL SELECT e.source_id FROM ops.extracts e WHERE $X_RETIRED) r
               GROUP BY source_id ORDER BY count(*) DESC, source_id LIMIT 10") \
    || die "query failed: retired examples"
  ret_note+="; e.g. $(printf '%s\n' "$detail" | paste -sd ';' -)"
fi
record retired "$((ret_art + ret_x))" info "$ret_note"

# 5 source inputs against the private inputs.jsonl
if [[ -n $INPUTS ]]; then
  mkdir -p "$tmp/inputs"
  find "$INPUTS" -type f ! -name .DS_Store -print0 >"$tmp/files" || die "cannot list --inputs $INPUTS"
  total=$(tr -cd '\0' <"$tmp/files" | wc -c | tr -d ' ')
  if [[ $total == 0 ]]; then
    record inputs 1 fail "no files in --inputs $INPUTS: an empty directory proves nothing (wrong path or not mounted?)"
  elif gh release download inputs -R "$PRIVATE_REPO" -p inputs.jsonl -D "$tmp/inputs" >/dev/null 2>&1 \
     && [[ -s $tmp/inputs/inputs.jsonl ]]; then
    { grep -oE '"sha256"[[:space:]]*:[[:space:]]*"[0-9a-fA-F]{64}"' "$tmp/inputs/inputs.jsonl" || true; } \
      | grep -oE '[0-9a-fA-F]{64}' | tr 'A-F' 'a-f' | sort -u >"$tmp/known"
    : >"$tmp/missing"
    while IFS= read -r -d '' f; do
      h=$(sha256_of "$f") || h=''
      [[ $h =~ ^[0-9a-f]{64}$ ]] && grep -qxF -- "$h" "$tmp/known" \
        || printf '%s\n' "${f#"$INPUTS"/}" >>"$tmp/missing"
    done <"$tmp/files"
    n=$(wc -l <"$tmp/missing" | tr -d ' ')
    if [[ $n == 0 ]]; then record inputs 0 ok "$total file(s) all listed"
    else record inputs "$n" fail "of $total file(s); e.g. $(head -10 "$tmp/missing" | paste -sd ';' -)"; fi
  else
    record inputs "$total" fail "release inputs of $PRIVATE_REPO missing or unreadable; $total file(s) unproven"
  fi
else
  record inputs - skip "no --inputs DIR given"
fi

# 6 the public repositories' own verify workflows (not archive-private: metered minutes)
if [[ $WORKFLOWS == 1 ]]; then
  bad=0 notes=''
  for repo in "$GAZ_REPO" "$SRC_REPO"; do
    branch=$(gh repo view "$repo" --json defaultBranchRef --jq .defaultBranchRef.name 2>/dev/null) || branch=''
    if [[ -z $branch ]]; then bad=$((bad + 1)); notes+="$repo: default branch unreadable; "; continue; fi
    since=$(utc "$(($(date +%s) - 10))")  # small allowance for clock skew with GitHub
    if ! out=$(gh workflow run verify.yml -R "$repo" --ref "$branch" 2>&1); then
      bad=$((bad + 1)); notes+="$repo: dispatch failed; "; continue
    fi
    # gh prints the created run's URL when GitHub returns it; otherwise look the
    # run up: verify.yml, dispatched on the default branch after `since`. Bounded
    # lookups, no pauses; a run GitHub has not listed yet is an error, not a fail.
    id=$({ printf '%s\n' "$out" | grep -oE '/actions/runs/[0-9]+' || true; } | head -1 | { grep -oE '[0-9]+$' || true; })
    tries=0
    while [[ -z $id && $tries -lt 30 ]]; do
      tries=$((tries + 1))
      id=$(gh run list -R "$repo" --workflow verify.yml --branch "$branch" --event workflow_dispatch --limit 20 \
             --json databaseId,createdAt,event,headBranch \
             --jq "[.[] | select(.event == \"workflow_dispatch\" and .headBranch == \"$branch\"
                                and .createdAt >= \"$since\")]
                   | sort_by(.createdAt) | .[0].databaseId // empty" 2>/dev/null) || id=''
      [[ $id =~ ^[0-9]+$ ]] || id=''
    done
    [[ -n $id ]] || die "$repo: the dispatched verify run is not listed yet after $tries lookups (GitHub can be slow to register it); run not found yet, nothing was judged: re-run the gate"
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
  # restricted PDFs (designation lists) live only in the private archive: they
  # are sampled with the private assets below, through the API
  PDF_OK="status = 'ok' AND mirror_verified_at IS NOT NULL AND mirror_sha256 = sha256
     AND coalesce(mirror_repo, '') <> '$PRIVATE_REPO'"
  verified=$(qn "verified PDFs" "SELECT count(*) FROM docs.files WHERE $PDF_OK")
  qf "$tmp/pdfs" "sample PDFs" "SELECT coalesce(mirror_url, '') || '|' || coalesce(mirror_sha256, '')
     FROM docs.files WHERE $PDF_OK ORDER BY random() LIMIT $SAMPLE"
  while IFS='|' read -r url want; do
    [[ -n $url && -n $want ]] || { bad=$((bad + 1)); bads+="PDF row without mirror_url;"; continue; }
    checked=$((checked + 1))
    if curl -sfL --retry 2 -o "$tmp/blob" "$url" && [[ $(sha256_of "$tmp/blob") == "$want" ]]; then :
    else bad=$((bad + 1)); bads+="$url;"; fi
  done <"$tmp/pdfs"
  want_pdfs=$(( verified < SAMPLE ? verified : SAMPLE ))

  private_where="coalesce(mirror_repo, '') = '$PRIVATE_REPO' AND mirror_asset_id IS NOT NULL AND mirror_verified_at IS NOT NULL"
  private_sql="SELECT mirror_asset_id::text AS asset, encode(sha256, 'hex') AS sha FROM ops.artifacts WHERE $private_where"
  if [[ $HAS_XMIRROR == 1 ]]; then
    private_sql+=" UNION ALL SELECT mirror_asset_id::text, encode(sha256, 'hex') FROM ops.extracts WHERE $private_where"
  fi
  private_sql+=" UNION ALL SELECT mirror_asset_id::text, sha256 FROM docs.files
     WHERE $private_where AND status = 'ok' AND mirror_sha256 = sha256"
  private_n=$(qn "private assets" "SELECT count(*) FROM ($private_sql) s")
  qf "$tmp/private" "sample private assets" \
    "SELECT asset || '|' || sha FROM ($private_sql) s ORDER BY random() LIMIT 20"
  pchecked=0
  while IFS='|' read -r asset want; do
    [[ -n $asset && -n $want ]] || { bad=$((bad + 1)); bads+="private row without asset;"; continue; }
    pchecked=$((pchecked + 1))
    if gh api -H 'Accept: application/octet-stream' "repos/$PRIVATE_REPO/releases/assets/$asset" >"$tmp/blob" 2>/dev/null \
       && [[ $(sha256_of "$tmp/blob") == "$want" ]]; then :
    else bad=$((bad + 1)); bads+="private asset $asset;"; fi
  done <"$tmp/private"
  want_private=$(( private_n < 20 ? private_n : 20 ))

  if [[ $checked -lt $want_pdfs ]]; then
    bad=$((bad + 1)); bads="only $checked of $want_pdfs PDF(s) checked;$bads"
  fi
  if [[ $pchecked -lt $want_private ]]; then
    bad=$((bad + 1)); bads="only $pchecked of $want_private private asset(s) checked;$bads"
  fi
  note="$checked of $verified verified PDF(s), $pchecked of $private_n private asset(s)"
  if [[ $bad == 0 ]]; then record sample 0 ok "$note"
  else record sample "$bad" fail "$note; $(printf '%s' "$bads" | cut -c1-600)"; fi
else
  record sample - skip "--sample 0"
fi

# ── report ──────────────────────────────────────────────────────────────────
fails=$(awk -F'\t' '$3 == "fail"' "$tmp/results" | wc -l | tr -d ' ')
skips=$(awk -F'\t' '$3 == "skip" { print $1 }' "$tmp/results" | paste -sd ',' -)
nskip=$(awk -F'\t' '$3 == "skip"' "$tmp/results" | wc -l | tr -d ' ')
others=$(awk -F'\t' '$3 != "ok" && $3 != "fail" && $3 != "skip" && $3 != "info"' "$tmp/results" | wc -l | tr -d ' ')
[[ $others == 0 ]] || die "internal: unknown check state"
if [[ $fails != 0 ]]; then verdict=fail rc=1
elif [[ $nskip != 0 ]]; then verdict=partial rc=3
else verdict=pass rc=0; fi

if [[ $JSON == 1 ]]; then
  awk -F'\t' -v ok="$([[ $rc == 0 ]] && echo true || echo false)" -v verdict="$verdict" '
    BEGIN { for (i = 1; i < 32; i++) ctl[sprintf("%c", i)] = sprintf("\\u%04x", i)
            ctl["\t"] = "\\t"; ctl["\n"] = "\\n"; ctl["\r"] = "\\r"
            printf "{\"ok\":%s,\"verdict\":\"%s\",\"checks\":[", ok, verdict }
    function esc(s,   out, i, c) {
      out = ""
      for (i = 1; i <= length(s); i++) {
        c = substr(s, i, 1)
        if (c == "\\") out = out "\\\\"
        else if (c == "\"") out = out "\\\""
        else if (c in ctl) out = out ctl[c]
        else out = out c
      }
      return out
    }
    { printf "%s{\"check\":\"%s\",\"count\":%s,\"state\":\"%s\",\"note\":\"%s\"}",
        (NR > 1 ? "," : ""), esc($1), ($2 ~ /^[0-9]+$/ ? $2 : "null"), esc($3), esc($4) }
    END { print "]}" }' "$tmp/results"
else
  printf '%-10s %8s  %-5s %s\n' CHECK COUNT STATE NOTE
  awk -F'\t' '{ printf "%-10s %8s  %-5s %s\n", $1, $2, $3, $4 }' "$tmp/results"
  case $verdict in
    pass) echo "verdict: PASS: full run, archive verified, local removal may proceed" ;;
    partial) echo "verdict: PARTIAL ($nskip skipped: $skips): do NOT remove anything local" ;;
    fail) echo "verdict: FAIL: $fails check(s) failed, do NOT remove anything local" ;;
  esac
fi
exit "$rc"
