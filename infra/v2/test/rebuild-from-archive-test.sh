#!/usr/bin/env bash
# Tests infra/v2/rebuild-from-archive.sh and restore-drill.sh --from-archive
# --plan with a stub `lanka` (LANKA_BIN) that records every call and answers
# `--help`, `--version` and `connector list` (two raster sources). No
# database, no network, no GitHub: the stub runs nothing.
#
# Asserts: --plan prints the steps in order (restore … rasters/<id> per
# source … tiles, portraits --allow-partial, analyses, serve, exports), runs no
# step and makes no directory; --skip rasters/<id> skips that source only and
# adds --skip-missing-dem to tiles, as does --skip rasters; an unknown step or
# raster source is refused; a failing raster source stops the run and names
# the exact --skip rasters/<id> to use; a full stubbed run calls the steps in
# order and prints its table; a non-empty --store is refused; the drill's
# --plan passes --skip through and creates nothing; no output carries the
# database password.
#
#   infra/v2/test/rebuild-from-archive-test.sh            # with bash on PATH
#   BASH_UNDER_TEST=/opt/homebrew/bin/bash infra/v2/test/rebuild-from-archive-test.sh
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
rebuild="$here/../rebuild-from-archive.sh"
drill="$here/../restore-drill.sh"
sh=${BASH_UNDER_TEST:-bash}
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

# ── the stub ─────────────────────────────────────────────────────────────────
stub="$work/lanka"
cat >"$stub" <<'STUB'
#!/usr/bin/env bash
# records its arguments; LANKA_STUB_FAIL=<words> fails a call whose arguments contain them
printf '%s\n' "$*" >>"$LANKA_STUB_LOG"
for a in "$@"; do
  if [[ $a == --help ]]; then
    echo "usage: lanka $* (stub) --from-dir --allow-partial --skip-missing-dem --force"
    exit 0
  fi
done
case "$*" in
  --version) echo "lanka 0.0.0-stub" ;;
  "connector list") printf 'copernicus-dem\traster\t1\nwb-pop\tcsv\t2\njrc-gsw\traster\t3\nseed\tcode\t-\n' ;;
esac
if [[ -n ${LANKA_STUB_FAIL:-} && "$*" == *"$LANKA_STUB_FAIL"* ]]; then
  echo "stub: $LANKA_STUB_FAIL fails (503 from its host)" >&2
  exit 3
fi
exit 0
STUB
chmod +x "$stub"

export LANKA_BIN=$stub LANKA_STUB_LOG="$work/calls" LANKA_TIPPECANOE=true
export LANKA_ARCHIVE_PRIVATE_REPO=test-org/archive-private
SECRET=s3cret-pw
URL="postgres://lanka:$SECRET@127.0.0.1:1/lanka_x"
snap="$work/snap"
mkdir -p "$snap"
echo '{}' >"$snap/state.json"

pass=0
ok() { pass=$((pass + 1)); printf 'ok %d - %s\n' "$pass" "$1"; }
bad() { printf 'FAIL - %s\n' "$1" >&2; printf '%s\n' "${2:-}" | sed 's/^/    /' >&2; exit 1; }
has() { grep -qF -- "$2" <<<"$1" || bad "$3: missing '$2'" "$1"; }
hasnt() { ! grep -qF -- "$2" <<<"$1" || bad "$3: unexpected '$2'" "$1"; }
no_secret() { hasnt "$1" "$SECRET" "$2 prints no password"; }
# rb OUT ERR ARGS...: runs the rebuild, its stdout into OUT, stderr into ERR; returns its exit
rb() {
  local o=$1 e=$2
  shift 2
  : >"$LANKA_STUB_LOG"
  local rc=0
  "$sh" "$rebuild" "$@" >"$o" 2>"$e" || rc=$?
  return $rc
}

# ── 1. --plan, nothing skipped ───────────────────────────────────────────────
rb "$work/out" "$work/err" --plan --db-url "$URL" --store "$work/new-store" --snapshot-dir "$snap" \
  || bad "--plan exits 0" "$(cat "$work/err")"
out=$(cat "$work/out")
steps=$(awk '{ print $1 }' <<<"$out" | paste -sd' ' -)
want="restore migrate inputs lookups rasters/copernicus-dem rasters/jrc-gsw tiles portraits analyses serve exports"
[[ $steps == "$want" ]] || bad "--plan lists the steps in order" "got:  $steps
want: $want"
ok "--plan lists every step in order, one per raster source"
has "$out" "portraits                  lanka civic portraits fetch --allow-partial" "portraits step"
has "$out" "analyses                   lanka ops prune-analyses --force" "analyses step"
has "$out" "exports                    lanka export build" "exports step"
has "$out" "rasters/jrc-gsw            lanka ingest run jrc-gsw --force" "raster step"
tiles=$(grep '^tiles ' <<<"$out")
hasnt "$tiles" "--skip-missing-dem" "tiles without a skipped raster"
ok "portraits --allow-partial, analyses, exports; tiles strict when no raster is skipped"
calls=$(cat "$LANKA_STUB_LOG")
hasnt "$calls" "ingest run copernicus-dem" "--plan runs no step"
hasnt "$calls" "restore-snapshot --db-url" "--plan runs no restore"
[[ ! -e $work/new-store ]] || bad "--plan makes no directory"
no_secret "$out$(cat "$work/err")" "--plan"
ok "--plan runs nothing, makes no directory, prints no password"

# ── 2. --skip rasters/<id> ───────────────────────────────────────────────────
rb "$work/out" "$work/err" --plan --db-url "$URL" --store "$work/new-store" --snapshot-dir "$snap" \
  --skip rasters/jrc-gsw || bad "--skip rasters/jrc-gsw exits 0" "$(cat "$work/err")"
out=$(cat "$work/out")
has "$out" "rasters/jrc-gsw            skipped (--skip)" "the skipped source"
has "$out" "rasters/copernicus-dem     lanka ingest run copernicus-dem --force" "the other source"
has "$(grep '^tiles ' <<<"$out")" "lanka tiles build --skip-missing-dem" "tiles after a skipped raster"
ok "--skip rasters/<id> skips that source only; tiles gets --skip-missing-dem"

# --skip given twice adds up; --skip rasters skips them all
rb "$work/out" "$work/err" --plan --db-url "$URL" --store "$work/new-store" --snapshot-dir "$snap" \
  --skip rasters --skip portraits,exports || bad "--skip rasters exits 0" "$(cat "$work/err")"
out=$(cat "$work/out")
has "$out" "rasters                    skipped (--skip)" "--skip rasters"
hasnt "$out" "rasters/" "--skip rasters lists no source"
has "$out" "portraits                  skipped (--skip)" "repeated --skip"
has "$out" "exports                    skipped (--skip)" "repeated --skip"
has "$(grep '^tiles ' <<<"$out")" "--skip-missing-dem" "tiles after --skip rasters"
ok "--skip rasters skips every source (tiles --skip-missing-dem); repeated --skip adds up"

# ── 3. refusals ──────────────────────────────────────────────────────────────
if rb "$work/out" "$work/err" --plan --db-url "$URL" --store "$work/new-store" --snapshot-dir "$snap" --skip rasters/nope; then
  bad "an unknown raster source is refused"
fi
has "$(cat "$work/err")" "--skip rasters/nope: no raster source nope in the registry (raster sources: copernicus-dem jrc-gsw)" "unknown source"
if rb "$work/out" "$work/err" --plan --db-url "$URL" --store "$work/new-store" --snapshot-dir "$snap" --skip serve; then
  bad "an unskippable step is refused"
fi
has "$(cat "$work/err")" "--skip: serve is not one of:" "unskippable step"
if rb "$work/out" "$work/err" --plan --db-url "$URL" --store "$work/new-store" --snapshot-dir "$snap" --skip 'rasters/../x'; then
  bad "a malformed raster id is refused"
fi
mkdir -p "$work/full-store" && touch "$work/full-store/x"
if rb "$work/out" "$work/err" --db-url "$URL" --store "$work/full-store" --snapshot-dir "$snap"; then
  bad "a non-empty --store is refused"
fi
has "$(cat "$work/err")" "is not empty" "non-empty store"
ok "unknown sources and steps, malformed ids and a non-empty --store are refused"

# ── 4. a failing raster source names its --skip ──────────────────────────────
export LANKA_STUB_FAIL="ingest run jrc-gsw"
if rb "$work/out" "$work/err" --db-url "$URL" --store "$work/s1" --snapshot-dir "$snap" --skip portraits; then
  bad "a failing raster source fails the run"
fi
unset LANKA_STUB_FAIL
err=$(cat "$work/err")
has "$err" "raster source jrc-gsw failed" "failure names the source"
has "$err" "--skip portraits,rasters/jrc-gsw" "failure names the exact --skip"
has "$err" "step rasters/jrc-gsw failed (exit 3)" "failure exit"
has "$(cat "$work/out")" "rasters/jrc-gsw              FAILED" "table marks the step"
hasnt "$(cat "$LANKA_STUB_LOG")" "tiles build --skip" "nothing runs after the failure"
[[ $(tail -1 "$LANKA_STUB_LOG") == "ingest run jrc-gsw --force" ]] || bad "the failed source is the last call" "$(cat "$LANKA_STUB_LOG")"
no_secret "$err$(cat "$work/out")" "a failed run"
ok "a failing raster source stops the run and names --skip rasters/<id>"

# ── 5. a full stubbed run with one source skipped ────────────────────────────
rb "$work/out" "$work/err" --db-url "$URL" --store "$work/s2" --snapshot-dir "$snap" --skip rasters/jrc-gsw \
  || bad "a stubbed run exits 0" "$(cat "$work/err")"
seq=$(grep -v -e '--help' -e '^--version$' -e '^connector list$' "$LANKA_STUB_LOG" | sed "s#$work#W#g; s#$SECRET#***#g")
want_seq="archive restore-snapshot --db-url postgres://lanka:***@127.0.0.1:1/lanka_x --from-dir W/snap
db migrate
sources fetch-inputs W/s2/inputs
grid lookups
ingest run copernicus-dem --force
tiles build --skip-missing-dem
civic portraits fetch --allow-partial
ops prune-analyses --force
serve rebuild
export build"
[[ $seq == "$want_seq" ]] || bad "the steps run in order" "got:
$seq
want:
$want_seq"
out=$(cat "$work/out")
for step in restore migrate inputs lookups rasters/copernicus-dem tiles portraits analyses serve exports total; do
  grep -qE "^$step +[0-9]+$" <<<"$out" || bad "table row $step" "$out"
done
grep -qE '^rasters/jrc-gsw +skipped$' <<<"$out" || bad "table row rasters/jrc-gsw skipped" "$out"
no_secret "$out$(cat "$work/err")" "a full run"
ok "a stubbed run calls every step in order and prints its table"

# ── 6. the drill's --plan ────────────────────────────────────────────────────
: >"$LANKA_STUB_LOG"
rc=0
DATABASE_URL="postgres://lanka:$SECRET@127.0.0.1:1/lanka" LANKA_DRILL_TMP="$work" LANKA_DB_CONTAINER=no-such-container \
  "$sh" "$drill" --from-archive --plan --snapshot-dir "$snap" --skip rasters/copernicus-dem >"$work/out" 2>"$work/err" || rc=$?
[[ $rc -eq 0 ]] || bad "the drill's --plan exits 0" "$(cat "$work/err")"
out=$(cat "$work/out")
has "$out" "rasters/copernicus-dem     skipped (--skip)" "the drill passes --skip through"
has "$out" "lanka archive restore-snapshot --db-url postgres://***@127.0.0.1:1/lanka_drill" "the drill's scratch database"
hasnt "$(cat "$LANKA_STUB_LOG")" "record-backup" "the drill's --plan records nothing"
[[ -z $(find "$work" -maxdepth 1 -name 'lanka-drill.*' -print -quit) ]] || bad "the drill's --plan makes no store"
no_secret "$out$(cat "$work/err")" "the drill's --plan"
if "$sh" "$drill" --plan >/dev/null 2>&1; then bad "--plan without --from-archive is refused"; fi
ok "the drill's --plan passes --skip through and creates nothing"

# shellcheck disable=SC2016 # expanded by the bash under test
echo "all $pass checks passed under bash $("$sh" -c 'echo "$BASH_VERSION"')"
