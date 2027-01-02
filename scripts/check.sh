#!/usr/bin/env bash
# Every check of the repository, on this machine, in parallel:
#
#   scripts/check.sh              # all of it
#   scripts/check.sh --web        # web, API and packages only
#   scripts/check.sh --engine     # engine only
#   scripts/check.sh --all        # also the archive harness when its code did not change
#
# Needs no Docker: the engine's database tests get a throwaway PostgreSQL 18
# with PostGIS (Homebrew: postgresql@18, postgis), started for the run with
# durability off and deleted afterwards. A check that skips itself for a
# missing database or tool fails the run. Logs: engine/target/checks/.
#
# scripts/ship.sh runs this before a deploy; a tree that passed in full is
# remembered (.git/lanka-checked), so nothing is tested twice.
set -euo pipefail

ROOT=$(cd "$(dirname "$0")/.." && pwd)
cd "$ROOT"
web=1 engine=1 all=0
case ${1:-} in
  '') ;;
  --web) engine=0 ;;
  --engine) web=0 ;;
  --all) all=1 ;;
  *) sed -n '2,9p' "$0"; exit 2 ;;
esac

# passed trees are remembered with the bundles they built: forget the last one
# before anything is built over them
MARK=$(git rev-parse --git-dir)/lanka-checked
rm -f "$MARK"

LOGS=$ROOT/engine/target/checks
rm -rf "$LOGS"; mkdir -p "$LOGS"
TMP=$(mktemp -d "${TMPDIR:-/tmp}/lanka-check.XXXXXX")
PG_BIN=${LANKA_PG_BIN:-/opt/homebrew/opt/postgresql@18/bin}
pg_started=0
cleanup() {
  if [[ $pg_started == 1 ]]; then "$PG_BIN/pg_ctl" -D "$TMP/pg" -m immediate stop >/dev/null 2>&1 || true; fi
  rm -rf "$TMP"
}
trap cleanup EXIT
trap 'exit 130' INT TERM

names=() pids=()
# run NAME CMD...: in the background, output to its log, one line at the end
run() {
  local name=$1; shift
  (
    s=$SECONDS
    if "$@" >"$LOGS/$name.log" 2>&1; then printf '  ok    %-14s %4ss\n' "$name" $((SECONDS - s))
    else printf '  FAIL  %-14s %4ss  %s\n' "$name" $((SECONDS - s)) "$LOGS/$name.log"; exit 1; fi
  ) &
  names+=("$name"); pids+=($!)
}

start_postgres() {
  [[ -x $PG_BIN/initdb ]] || { echo "no PostgreSQL 18 in $PG_BIN: brew install postgresql@18 postgis (or set LANKA_PG_BIN)" >&2; exit 1; }
  local tool port
  for tool in tippecanoe pdftotext tesseract cargo-nextest; do
    command -v "$tool" >/dev/null || { echo "missing $tool: brew install tippecanoe poppler tesseract cargo-nextest" >&2; exit 1; }
  done
  port=$(python3 -I -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1])')
  LC_ALL=C "$PG_BIN/initdb" -D "$TMP/pg" -U lanka --auth=trust -E UTF8 --locale=C.UTF-8 --no-sync --no-data-checksums >"$LOGS/postgres.log" 2>&1
  "$PG_BIN/pg_ctl" -D "$TMP/pg" -w -l "$LOGS/postgres.log" -o "-p $port -c listen_addresses=127.0.0.1 -c unix_socket_directories= -c fsync=off -c synchronous_commit=off -c full_page_writes=off -c max_connections=300 -c shared_buffers=1GB" start >/dev/null
  pg_started=1
  # a password, though the server asks for none: a test checks that it never
  # shows up in pg_dump's arguments
  export LANKA_TEST_DATABASE_URL=postgres://lanka:check-only@127.0.0.1:$port/postgres
}

# What the archive's failure-injection harness (pg_text_split_invariants) is
# made of: the sources of lanka-ingest and of the workspace crates it links,
# the migrations, the harness itself, the lock file and the compiler.
harness_inputs() {
  local c paths=(engine/Cargo.toml engine/Cargo.lock engine/migrations scripts/cargo-check.toml
    engine/crates/lanka-ingest/tests/common engine/crates/lanka-ingest/tests/pg_text_split_invariants.rs)
  for c in $(cd engine && cargo +1.94 tree --locked -p lanka-ingest -e normal,build --prefix none | grep -oE '^lanka-[a-z-]+' | sort -u); do
    paths+=("engine/crates/$c/src" "engine/crates/$c/Cargo.toml")
    if [[ -f engine/crates/$c/build.rs ]]; then paths+=("engine/crates/$c/build.rs"); fi
  done
  { rustc +1.94 --version; git ls-files -co --exclude-standard -- "${paths[@]}" | LC_ALL=C sort | while read -r f; do shasum -a 256 "$f"; done; } | shasum -a 256 | cut -c1-32
}

engine_tests() {
  # The harness replays hundreds of archive runs, thousands of git commands,
  # with a fixed seed: minutes on a Mac, and the same answer for the same
  # code. It runs again only when that code changed (--all: always).
  local select=() passed
  passed=$ROOT/engine/target/checks-passed/harness-$(harness_inputs)
  if [[ -f $passed && $all == 0 ]]; then
    echo "archive harness: its code is unchanged since it passed on $(cat "$passed")"
    select=(-E 'not binary(=pg_text_split_invariants)')
  fi
  # throwaway git repositories need no flush to disk (very slow on macOS) and no gc
  export GIT_CONFIG_COUNT=3 GIT_CONFIG_KEY_0=core.fsync GIT_CONFIG_VALUE_0=none \
    GIT_CONFIG_KEY_1=gc.auto GIT_CONFIG_VALUE_1=0 GIT_CONFIG_KEY_2=maintenance.auto GIT_CONFIG_VALUE_2=false
  cd engine
  LANKA_SPLIT_HARNESS_JOBS=${LANKA_SPLIT_HARNESS_JOBS:-12} PATH=$PG_BIN:$PATH \
    cargo +1.94 nextest run --config ../scripts/cargo-check.toml --workspace --locked \
    --no-fail-fast --success-output final --failure-output final ${select[@]+"${select[@]}"} || return 1
  if grep -E 'skipping: LANKA_TEST_DATABASE_URL|no tippecanoe|skipping: pg_(dump|restore)' "$LOGS/engine-tests.log"; then
    echo "a database or tile test skipped itself"; return 1
  fi
  if [[ ${#select[@]} == 0 ]]; then mkdir -p "${passed%/*}"; date '+%Y-%m-%d %H:%M' >"$passed"; fi
}
engine_fmt() { cd engine && cargo +1.94 fmt --check; }
# its own target directory, or it would wait for the test build's lock
engine_clippy() { cd engine && CARGO_TARGET_DIR=target/clippy cargo +1.94 clippy --workspace --all-targets --locked -- -D warnings; }
# in order: its tests check a generated file that its build writes
web_v2() { pnpm --filter @lanka-data-layer/web-v2 run test && pnpm --filter @lanka-data-layer/web-v2 run build && pnpm --filter @lanka-data-layer/web-v2 run lint; }
web_v1() {
  pnpm --filter ./packages/admin --filter ./packages/postal --filter ./packages/electoral --filter ./packages/census run build &&
    pnpm --filter @lanka-data-layer/web run build
}

clean() { [[ -z $(git status --porcelain) ]]; }

echo "checks (logs in engine/target/checks)"
if [[ $web == 1 ]]; then
  # pnpm's own note that everything is installed; after a filtered install it
  # is wrong and pnpm then leaves whole projects without node_modules
  rm -f node_modules/.pnpm-workspace-state.json
  pnpm install --frozen-lockfile >"$LOGS/install.log" 2>&1 || { tail -20 "$LOGS/install.log"; exit 1; }
fi
if [[ $engine == 1 ]]; then start_postgres; fi
run alerts python3 -I infra/alerts/test_alerts.py
if [[ $engine == 1 ]]; then
  run engine-fmt engine_fmt
  run engine-clippy engine_clippy
  run engine-tests engine_tests
fi
if [[ $web == 1 ]]; then
  run unit-tests pnpm -r --filter '!@lanka-data-layer/web-v2' test
  run web-v1 web_v1
  run web-v2 web_v2
fi

failed=0
for i in "${!pids[@]}"; do wait "${pids[$i]}" || failed=1; done
if [[ $failed == 1 ]]; then echo "FAILED in ${SECONDS}s"; exit 1; fi
echo "all passed in ${SECONDS}s"
if [[ $web == 1 && $engine == 1 ]] && clean; then git write-tree >"$MARK"; fi
