#!/usr/bin/env bash
# Tests infra/v2/verify-archive.sh against a throwaway PostgreSQL (Docker,
# pinned image, published on a random 127.0.0.1 port, removed afterwards)
# holding only the tables and columns the gate reads. `gh` and `curl` are
# stubs on PATH, so nothing reaches GitHub or the network.
#
# Asserts: a fully verified archive exits 0; every way the gate used to pass
# wrongly now exits non-zero (a failing sample query, an unproven extract
# before migration 0028, a stale extractor version, a proof that rests on a
# purged unmirrored artifact, NULL mirror columns, a skipped check, an
# unreachable database, an empty --inputs directory, a dispatched verify run
# GitHub has not listed yet); a retired source's never-mirrored files are
# listed but do not block, unless a source that is not retired also uses them
# (one row per sha256); a title-only text (migration 0031) counts as verified
# only through a private tarball recorded in archive-private; a restricted
# PDF archived only in archive-private is sampled through the API, never by
# its public URL; no run that
# reaches a verdict prints the ERR trap's "unexpected failure" message.
#
#   infra/v2/test/verify-archive-test.sh
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
gate="$here/../verify-archive.sh"
image="${PG_IMAGE:-postgres:18.4-alpine}"
name="lanka-verify-archive-test-$$"
work="$(mktemp -d)"
trap 'docker rm -f "$name" >/dev/null 2>&1 || true; rm -rf "$work"' EXIT

PRIVATE=lanka-data-layer/archive-private
SRC=lanka-data-layer/archive-sources
GAZ=lanka-data-layer/archive-gazettes

docker run -d --name "$name" --memory 384m -e POSTGRES_USER=lanka -e POSTGRES_DB=lanka \
  -e POSTGRES_PASSWORD=test -p 127.0.0.1::5432 "$image" >/dev/null
# TCP only answers once the final server is up (the init server is socket-only);
# a bounded number of immediate re-checks, no fixed pauses
tries=0
until docker exec "$name" pg_isready -q -h 127.0.0.1 -U lanka -t 5; do
  tries=$((tries + 1))
  [[ $tries -lt 600 ]] || { echo "postgres did not start" >&2; docker logs "$name" >&2; exit 1; }
done
port=$(docker port "$name" 5432/tcp | head -1 | sed 's/.*://')
P() { docker exec -i "$name" psql -X -q -U lanka -d lanka -v ON_ERROR_STOP=1 >/dev/null; }

# ── stubs: gh and curl serve files from $work/blobs ─────────────────────────
mkdir -p "$work/bin" "$work/blobs" "$work/inputs"
cat >"$work/bin/gh" <<'EOF'
#!/usr/bin/env bash
# gh stub for verify-archive-test.sh
blobs=${STUB_BLOBS:?}
case "$1 $2" in
  "release download")
    dir=''; while [[ $# -gt 0 ]]; do [[ $1 == -D ]] && dir=$2; shift; done
    [[ ${STUB_NO_INPUTS:-0} == 1 ]] && exit 1
    cp "$blobs/inputs.jsonl" "$dir/inputs.jsonl" ;;
  "repo view") echo main ;;
  "workflow run")
    printf 'dispatch %s\n' "$*" >>"${STUB_LOG:?}"
    [[ ${STUB_DISPATCH_RC:-0} == 0 ]] || exit "$STUB_DISPATCH_RC"
    # newer GitHub returns the created run; gh prints its URL
    [[ ${STUB_RUN_URL:-0} == 1 ]] && echo "https://github.com/x/y/actions/runs/5151"
    exit 0 ;;
  "run list")
    # only a lookup filtered on the default branch finds the run
    [[ ${STUB_RUN_LIST_EMPTY:-0} == 1 || " $* " != *" --branch main "* ]] || echo 4242 ;;
  "run watch") printf 'watch %s\n' "$3" >>"${STUB_LOG:?}"; exit "${STUB_WATCH_RC:-0}" ;;
  api*) for a in "$@"; do last=$a; done; cat "$blobs/asset-${last##*/}" ;;
  *) echo "gh stub: unexpected $*" >&2; exit 1 ;;
esac
EOF
cat >"$work/bin/curl" <<'EOF'
#!/usr/bin/env bash
# curl stub for verify-archive-test.sh: -o FILE URL, URL ends in a blob name
out=''; url=''
while [[ $# -gt 0 ]]; do
  case $1 in -o) out=$2; shift 2 ;; --retry) shift 2 ;; -*) shift ;; *) url=$1; shift ;; esac
done
cp "${STUB_BLOBS:?}/${url##*/}" "$out"
EOF
chmod +x "$work/bin/gh" "$work/bin/curl"

sha() { if command -v sha256sum >/dev/null; then sha256sum | cut -d' ' -f1; else shasum -a 256 | cut -d' ' -f1; fi; }
printf 'pdf one' >"$work/blobs/d1-en.pdf";        PDF1=$(sha <"$work/blobs/d1-en.pdf")
printf 'artifact one' >"$work/blobs/a1";          A1=$(sha <"$work/blobs/a1")
printf 'artifact two' >"$work/blobs/asset-77";    A2=$(sha <"$work/blobs/asset-77")
printf 'extract two' >"$work/blobs/asset-78";     X2=$(sha <"$work/blobs/asset-78")
printf 'extract one' >"$work/blobs/x1";           X1=$(sha <"$work/blobs/x1")
printf 'pdf restricted' >"$work/blobs/asset-79";  PDF2=$(sha <"$work/blobs/asset-79")
printf 'an input' >"$work/inputs/source.xlsx";    IN1=$(sha <"$work/inputs/source.xlsx")
printf '{"path":"source.xlsx","sha256":"%s"}\n' "$IN1" >"$work/blobs/inputs.jsonl"

# A fully verified archive: one PDF with text in the public tarball, one
# land-acquisition PDF whose text is in the private tarball (migration 0031),
# artifact 1 public, artifact 2 private, extract 1 proven by a rebuild on
# artifact 1, extract 2 (OCR, never rebuildable) mirrored privately, and one
# designation-list PDF archived only in the private archive (asset 79).
reset() {
  P <<SQL
SET client_min_messages = warning;
DROP SCHEMA IF EXISTS docs CASCADE; DROP SCHEMA IF EXISTS ops CASCADE; DROP SCHEMA IF EXISTS catalog CASCADE;
CREATE SCHEMA docs; CREATE SCHEMA ops; CREATE SCHEMA catalog;
CREATE TABLE catalog.sources (id text PRIMARY KEY, status text NOT NULL);
INSERT INTO catalog.sources VALUES ('cbsl', 'active'), ('ocr', 'active'), ('gone', 'retired');
CREATE TABLE docs.documents (doc_id text PRIMARY KEY, kind text);
CREATE TABLE docs.text_archives (month text, scope text, repo text, PRIMARY KEY (month, scope));
CREATE TABLE docs.files (doc_id text, lang text, status text, sha256 text,
  mirror_url text, mirror_sha256 text, mirror_verified_at timestamptz,
  text_sha256 text, text_mirror_sha256 text, text_mirror_verified_at timestamptz,
  text_mirror_month text, text_mirror_scope text, mirror_repo text, mirror_asset_id bigint);
CREATE TABLE ops.artifacts (id bigint PRIMARY KEY, source_id text, sha256 bytea, purged_at timestamptz,
  mirror_repo text, mirror_sha256 text, mirror_asset_id bigint, mirror_verified_at timestamptz);
CREATE TABLE ops.extracts (id bigint PRIMARY KEY, source_id text, sha256 bytea, extractor_ver text,
  rebuild_verified_at timestamptz, rebuild_extractor_ver text,
  mirror_repo text, mirror_url text, mirror_asset_id bigint, mirror_verified_at timestamptz);
CREATE TABLE ops.extract_artifacts (extract_id bigint, idx int, artifact_id bigint);
CREATE TABLE ops.ingestion_runs (id bigint PRIMARY KEY, source_id text);
CREATE TABLE ops.run_artifacts (run_id bigint, artifact_id bigint);
CREATE TABLE ops.run_extracts (run_id bigint, extract_id bigint);
INSERT INTO docs.documents VALUES ('d1', 'appointments'), ('d2', 'appointments'), ('d3', 'land_acquisition'),
  ('d4', 'designation_lists');
INSERT INTO docs.text_archives VALUES ('2026-11', 'public', '$GAZ'), ('2026-11', 'private', '$PRIVATE');
INSERT INTO docs.files VALUES ('d1', 'en', 'ok', '$PDF1', 'https://example.invalid/d1-en.pdf', '$PDF1', now(),
  'tt', 'tt', now(), '2026-11', 'public', '$GAZ', 5),
  ('d2', 'si', 'missing', NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL),
  ('d3', 'en', 'ok', '$PDF1', 'https://example.invalid/d1-en.pdf', '$PDF1', now(),
  'uu', 'uu', now(), '2026-11', 'private', '$GAZ', 6),
  ('d4', 'en', 'ok', '$PDF2', 'https://example.invalid/not-public/d4_en.pdf', '$PDF2', now(),
  'vv', 'vv', now(), '2026-11', 'private', '$PRIVATE', 79);
INSERT INTO ops.artifacts VALUES
  (1, 'cbsl', decode('$A1', 'hex'), NULL, '$SRC', '$A1', 11, now()),
  (2, 'cbsl', decode('$A2', 'hex'), NULL, '$PRIVATE', '$A2', 77, now());
INSERT INTO ops.extracts VALUES
  (1, 'cbsl', decode('$X1', 'hex'), '1.0', now(), '1.0', NULL, NULL, NULL, NULL),
  (2, 'ocr', decode('$X2', 'hex'), '1.0', NULL, NULL, '$PRIVATE', 'https://example.invalid/x2', 78, now());
INSERT INTO ops.extract_artifacts VALUES (1, 0, 1), (2, 0, 2);
INSERT INTO ops.ingestion_runs VALUES (1, 'cbsl'), (2, 'ocr');
INSERT INTO ops.run_artifacts VALUES (1, 1), (2, 2);
INSERT INTO ops.run_extracts VALUES (1, 1), (2, 2);
SQL
}

pass=0 failed=0
# expect RC DESCRIPTION [SQL] -- GATE ARGS: reset, apply SQL, run the gate, compare its exit code.
expect() {
  local want=$1 what=$2 sql=$3; shift 4
  reset
  [[ -z $sql ]] || printf '%s\n' "$sql" | P
  local rc=0
  : >"$work/stub.log"
  env PATH="$work/bin:$PATH" STUB_BLOBS="$work/blobs" STUB_LOG="$work/stub.log" \
    LANKA_DB_CONTAINER="${TEST_CONTAINER:-$name}" \
    "$gate" "$@" >"$work/out" 2>&1 || rc=$?
  if [[ $rc == "$want" ]]; then pass=$((pass + 1)); printf 'ok    %-62s exit %s\n' "$what" "$rc"
  else failed=$((failed + 1)); printf 'FAIL  %-62s exit %s, want %s\n' "$what" "$rc" "$want"; sed 's/^/      /' "$work/out"; fi
  # the ERR trap's message is for the unexpected only: never on a run that ends
  # in a verdict (exit 0, 1, 3), nor on an expected error (exit 2 with a reason)
  if grep -q 'unexpected failure' "$work/out"; then
    failed=$((failed + 1)); printf 'FAIL  %-62s printed the ERR trap message\n' "$what"; sed 's/^/      /' "$work/out"
  fi
}
FULL=(--inputs "$work/inputs" --sample 5)

expect 0 "fully verified, full run" "" -- "${FULL[@]}"
expect 0 "fully verified, pre-0028, every extract proven" \
  "ALTER TABLE ops.extracts DROP COLUMN mirror_repo, DROP COLUMN mirror_url, DROP COLUMN mirror_asset_id, DROP COLUMN mirror_verified_at;
   DELETE FROM ops.extracts WHERE id = 2;" -- "${FULL[@]}"

# B1: query failures must not read as zero
expect 2 "sample query SQL error (mirror_url renamed)" \
  "ALTER TABLE docs.files RENAME mirror_url TO mirror_url_x" -- "${FULL[@]}"
expect 2 "private sample query SQL error (mirror_asset_id renamed)" \
  "ALTER TABLE ops.artifacts RENAME mirror_asset_id TO mirror_asset_x" -- "${FULL[@]}"
expect 1 "sample: verified PDFs exist but none checkable" \
  "UPDATE docs.files SET mirror_url = NULL" -- "${FULL[@]}"
expect 1 "sample: downloaded PDF does not match" \
  "UPDATE docs.files SET sha256 = repeat('0', 64), mirror_sha256 = repeat('0', 64)" -- "${FULL[@]}"
expect 1 "sample: a private (restricted) PDF does not match" \
  "UPDATE docs.files SET sha256 = repeat('1', 64), mirror_sha256 = repeat('1', 64) WHERE doc_id = 'd4'" -- "${FULL[@]}"
expect 2 "count query SQL error (status renamed)" \
  "ALTER TABLE docs.files RENAME status TO status_x" -- "${FULL[@]}"

# B2: no migration 0028 is not a skip
expect 1 "pre-0028 with an unproven extract" \
  "ALTER TABLE ops.extracts DROP COLUMN mirror_repo, DROP COLUMN mirror_url, DROP COLUMN mirror_asset_id, DROP COLUMN mirror_verified_at;
   UPDATE ops.extracts SET rebuild_verified_at = NULL WHERE id = 1; DELETE FROM ops.extracts WHERE id = 2;" -- "${FULL[@]}"
expect 1 "pre-0028, the OCR extract (only mirrorable) is unproven" \
  "ALTER TABLE ops.extracts DROP COLUMN mirror_repo, DROP COLUMN mirror_url, DROP COLUMN mirror_asset_id, DROP COLUMN mirror_verified_at" \
  -- "${FULL[@]}"

# B3: the engine's proof rule
expect 1 "stale extractor version" "UPDATE ops.extracts SET extractor_ver = '2.0' WHERE id = 1" -- "${FULL[@]}"
expect 1 "rebuild_extractor_ver NULL" "UPDATE ops.extracts SET rebuild_extractor_ver = NULL WHERE id = 1" -- "${FULL[@]}"
expect 1 "proven from a purged, unmirrored artifact" \
  "UPDATE ops.artifacts SET purged_at = now(), mirror_verified_at = NULL WHERE id = 1" -- "${FULL[@]}"
expect 1 "proven from an artifact verified only in another repo" \
  "UPDATE ops.artifacts SET mirror_repo = 'lanka-data-layer/archive-gazettes' WHERE id = 1" -- "${FULL[@]}"
expect 1 "extract mirrored in some other repo" \
  "UPDATE ops.extracts SET mirror_repo = 'someone/else' WHERE id = 2" -- "${FULL[@]}"
expect 1 "extract mirror_verified_at without mirror_url" \
  "UPDATE ops.extracts SET mirror_url = NULL WHERE id = 2" -- "${FULL[@]}"
expect 1 "artifact mirror_repo NULL" "UPDATE ops.artifacts SET mirror_repo = NULL WHERE id = 1" -- "${FULL[@]}"
expect 1 "artifact mirror_sha256 NULL" "UPDATE ops.artifacts SET mirror_sha256 = NULL WHERE id = 1" -- "${FULL[@]}"
expect 1 "pdf ok with sha256 NULL" "UPDATE docs.files SET sha256 = NULL, mirror_sha256 = NULL WHERE doc_id = 'd1'" -- "${FULL[@]}"
expect 1 "text not in a tarball" "UPDATE docs.files SET text_mirror_sha256 = 'zz'" -- "${FULL[@]}"

# out_has WHAT FILE PATTERN: the last run's output (or stub log) contains PATTERN
out_has() {
  if grep -qE -- "$3" "$2"; then pass=$((pass + 1)); printf 'ok    %s\n' "$1"
  else failed=$((failed + 1)); printf 'FAIL  %s: no /%s/ in\n' "$1" "$3"; sed 's/^/      /' "$2"; fi
}

# retired sources (owner policy: dropped): never-mirrored files are listed, not failed
RETIRED_UNMIRRORED="INSERT INTO ops.artifacts VALUES (3, 'gone', decode(repeat('ab', 32), 'hex'), NULL, NULL, NULL, NULL, NULL);
  INSERT INTO ops.extracts VALUES (3, 'gone', decode(repeat('cd', 32), 'hex'), '1.0', NULL, NULL, NULL, NULL, NULL, NULL);
  INSERT INTO ops.extract_artifacts VALUES (3, 0, 3);"
expect 0 "retired source, never mirrored: listed, does not block" "$RETIRED_UNMIRRORED" -- "${FULL[@]}"
out_has "retired line counts the artifact and the extract" "$work/out" \
  '^retired +2  info +retired, not archived: 2 \(1 artifact\(s\), 1 extract\(s\).*e\.g\. gone:2'
expect 0 "retired source, pre-0028, unproven extract: listed, does not block" \
  "$RETIRED_UNMIRRORED
   ALTER TABLE ops.extracts DROP COLUMN mirror_repo, DROP COLUMN mirror_url, DROP COLUMN mirror_asset_id, DROP COLUMN mirror_verified_at;
   DELETE FROM ops.extracts WHERE id = 2;" -- "${FULL[@]}"
expect 1 "same files, source active again: they fail" \
  "$RETIRED_UNMIRRORED UPDATE catalog.sources SET status = 'active' WHERE id = 'gone';" -- "${FULL[@]}"
expect 1 "retired source, mirrored artifact with a wrong digest: still checked" \
  "UPDATE catalog.sources SET status = 'retired' WHERE id = 'cbsl'; UPDATE ops.artifacts SET mirror_sha256 = 'zz' WHERE id = 1" \
  -- "${FULL[@]}"
expect 1 "retired source, mirrored extract in some other repo: still checked" \
  "UPDATE catalog.sources SET status = 'retired' WHERE id = 'ocr'; UPDATE ops.extracts SET mirror_repo = 'someone/else' WHERE id = 2" \
  -- "${FULL[@]}"
# one row per sha256: a retired owner's file that a live source also uses is live data
expect 1 "retired owner's artifact read by a live source's extract: fails" \
  "$RETIRED_UNMIRRORED
   INSERT INTO ops.extracts VALUES (4, 'cbsl', decode(repeat('ef', 32), 'hex'), '1.0', NULL, NULL, NULL, NULL, NULL, NULL);
   INSERT INTO ops.extract_artifacts VALUES (4, 0, 3);" -- "${FULL[@]}"
out_has "the shared artifact is counted under artifacts" "$work/out" '^artifacts +1  fail +e\.g\. gone:1'
expect 1 "retired owner's artifact fetched by a live source's run: fails" \
  "$RETIRED_UNMIRRORED INSERT INTO ops.run_artifacts VALUES (1, 3);" -- "${FULL[@]}"
out_has "the run-shared artifact is counted under artifacts" "$work/out" '^artifacts +1  fail +e\.g\. gone:1'
out_has "the retired line no longer counts it" "$work/out" '^retired +1  info '
expect 1 "retired owner's extract reused by a live source's run: fails" \
  "$RETIRED_UNMIRRORED INSERT INTO ops.run_extracts VALUES (1, 3);" -- "${FULL[@]}"
out_has "the shared extract is counted under extracts" "$work/out" '^extracts +1  fail +e\.g\. gone:1'
expect 1 "same, pre-0028: the shared extract fails" \
  "$RETIRED_UNMIRRORED INSERT INTO ops.run_extracts VALUES (1, 3);
   ALTER TABLE ops.extracts DROP COLUMN mirror_repo, DROP COLUMN mirror_url, DROP COLUMN mirror_asset_id, DROP COLUMN mirror_verified_at;
   DELETE FROM ops.extracts WHERE id = 2;" -- "${FULL[@]}"
out_has "pre-0028 shared extract is counted under extracts" "$work/out" '^extracts +1  fail '
expect 0 "retired owner's files used only by other retired sources: still listed" \
  "$RETIRED_UNMIRRORED
   INSERT INTO catalog.sources VALUES ('gone2', 'retired');
   INSERT INTO ops.ingestion_runs VALUES (9, 'gone2');
   INSERT INTO ops.run_artifacts VALUES (9, 3); INSERT INTO ops.run_extracts VALUES (9, 3);
   INSERT INTO ops.extracts VALUES (5, 'gone2', decode(repeat('12', 32), 'hex'), '1.0', NULL, NULL, NULL, NULL, NULL, NULL);
   INSERT INTO ops.extract_artifacts VALUES (5, 0, 3);" -- "${FULL[@]}"
out_has "retired-only use stays on the retired line" "$work/out" '^retired +3  info '

expect 0 "nothing retired: retired line reads 0" "" -- "${FULL[@]}"
out_has "retired line present with 0" "$work/out" '^retired +0  info '

# S1 (migration 0031): title-only text counts only through the private archive
expect 1 "title-only text verified only in a public tarball" \
  "UPDATE docs.files SET text_mirror_scope = 'public' WHERE doc_id = 'd3'" -- "${FULL[@]}"
expect 1 "title-only text in a private tarball of another repository" \
  "UPDATE docs.text_archives SET repo = '$GAZ' WHERE scope = 'private'" -- "${FULL[@]}"
expect 1 "title-only text whose private archive row is missing" \
  "DELETE FROM docs.text_archives WHERE scope = 'private'" -- "${FULL[@]}"
expect 1 "unclassified gazette (kind NULL) verified only in a public tarball" \
  "UPDATE docs.documents SET kind = NULL WHERE doc_id = 'd1'" -- "${FULL[@]}"
expect 1 "weekly legal section verified only in a public tarball" \
  "UPDATE docs.documents SET kind = 'weekly_legal' WHERE doc_id = 'd1'" -- "${FULL[@]}"
expect 1 "a gazette reclassified to designation lists, text still public" \
  "UPDATE docs.documents SET kind = 'designation_lists' WHERE doc_id = 'd1'" -- "${FULL[@]}"
expect 0 "a public kind verified in the public tarball, the land text private" "" -- "${FULL[@]}"
expect 1 "pre-0031 with title-only text: it has no private copy" \
  "ALTER TABLE docs.files DROP COLUMN text_mirror_scope" -- "${FULL[@]}"
expect 0 "pre-0031 without title-only text" \
  "ALTER TABLE docs.files DROP COLUMN text_mirror_scope; DELETE FROM docs.files WHERE doc_id IN ('d3', 'd4')" -- "${FULL[@]}"

# other checks
mkdir -p "$work/empty-inputs"
expect 1 "empty --inputs directory" "" -- --inputs "$work/empty-inputs" --sample 5
out_has "empty --inputs names the directory" "$work/out" "no files in --inputs $work/empty-inputs"
expect 1 "input file not in inputs.jsonl" "" -- --inputs "$here" --sample 5
STUB_NO_INPUTS=1 expect 1 "inputs.jsonl unreadable" "" -- "${FULL[@]}"
STUB_WATCH_RC=1 expect 1 "verify workflow failed" "" -- "${FULL[@]}"
STUB_DISPATCH_RC=1 expect 1 "verify workflow dispatch failed" "" -- "${FULL[@]}"
expect 0 "verify run looked up on the default branch" "" -- "${FULL[@]}"
out_has "dispatched on the default branch" "$work/stub.log" '^dispatch workflow run verify.yml -R [^ ]+ --ref main$'
out_has "the looked-up run is watched" "$work/stub.log" '^watch 4242$'
STUB_RUN_LIST_EMPTY=1 expect 2 "dispatched run not listed yet: error, not a fail" "" -- "${FULL[@]}"
out_has "run not found says re-run the gate" "$work/out" 'run not found yet.*re-run the gate'
STUB_RUN_URL=1 STUB_RUN_LIST_EMPTY=1 expect 0 "run id from gh's dispatch output, no lookup needed" "" -- "${FULL[@]}"
out_has "the dispatched run is watched" "$work/stub.log" '^watch 5151$'

# skipped checks are never a pass
expect 3 "--no-workflows" "" -- "${FULL[@]}" --no-workflows
expect 3 "--sample 0" "" -- --inputs "$work/inputs" --sample 0
expect 3 "no --inputs" "" -- --sample 5
expect 1 "skip plus a failure is a failure" \
  "UPDATE ops.extracts SET extractor_ver = '2.0' WHERE id = 1" -- --no-workflows --sample 0

# database access
TEST_CONTAINER=lanka-no-such-container-$$ expect 2 "wrong container: cannot reach database" "" -- "${FULL[@]}"
if grep -q 'cannot reach database' "$work/out"; then pass=$((pass + 1)); echo "ok    wrong container says \"cannot reach database\""
else failed=$((failed + 1)); echo "FAIL  wrong container message:"; cat "$work/out"; fi
if command -v psql >/dev/null; then
  DATABASE_URL="postgresql://lanka:test@127.0.0.1:$port/lanka" expect 0 "--psql url, fully verified" "" -- --psql url "${FULL[@]}"
  DATABASE_URL="postgresql://lanka:test@127.0.0.1:$port/lanka?options=-c%20default_transaction_read_only%3Doff" \
    expect 2 "--psql url with read-only overridden" "" -- --psql url "${FULL[@]}"
else
  echo "skip  --psql url cases (psql not installed)"
fi

# JSON stays valid with control characters in a note
printf 'x' >"$work/inputs/$(printf 'bad\001name')"
reset
rc=0
env PATH="$work/bin:$PATH" STUB_BLOBS="$work/blobs" STUB_LOG="$work/stub.log" LANKA_DB_CONTAINER="$name" \
  "$gate" "${FULL[@]}" --json >"$work/json" 2>/dev/null || rc=$?
if [[ $rc == 1 ]] && python3 -c 'import json,sys; d=json.load(sys.stdin); assert d["ok"] is False and d["verdict"] == "fail"' <"$work/json"; then
  pass=$((pass + 1)); echo "ok    --json with a control character in a note is valid JSON"
else
  failed=$((failed + 1)); echo "FAIL  --json output (exit $rc)"; cat "$work/json"
fi

echo "$pass passed, $failed failed"
[[ $failed == 0 ]]
