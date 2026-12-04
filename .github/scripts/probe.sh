#!/usr/bin/env bash
# External health probe for Lanka Data Layer. Used by .github/workflows/monitor.yml;
# also runnable locally:  BASE_URL=https://lanka-data-layer.prabhavalabs.com .github/scripts/probe.sh
#
# Writes $OUT_DIR/probe.json  {ok, failures[], notes[], checks[], summary}
# and prints a table. Exit status is always 0 unless the script itself breaks;
# the caller decides what a failure means (it needs 2 in a row to alert).
#
# Failure rules (docs/architecture-v2/07-operations.md §10):
#   web      GET /            200, body is the web-v2 shell (<div id="root"> + module script), < 3 s
#   v1       GET /v1/health   200, < 3 s
#   v2       GET /v2/health   200, < 3 s
#   status   GET /v2/status   200, JSON, overall == ok (degraded and failing both fail), < 5 s
#   tls      certificate valid for more than 14 more days
# An old engine that still serves the pre-monitoring /v2/status shape (no `components`)
# is noted, not failed.
set -uo pipefail

BASE_URL="${BASE_URL:-https://lanka-data-layer.prabhavalabs.com}"
OUT_DIR="${OUT_DIR:-.}"
FAST_S="${FAST_S:-3}"
STATUS_S="${STATUS_S:-5}"
TLS_MIN_DAYS="${TLS_MIN_DAYS:-14}"
mkdir -p "$OUT_DIR"
host="${BASE_URL#*://}"
host="${host%%/*}"

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
checks='[]'
failures='[]'
notes='[]'

add_check() { # name ok detail http time_s
  checks="$(jq -c --arg n "$1" --argjson ok "$2" --arg d "$3" --arg h "$4" --arg t "$5" \
    '. + [{name:$n, ok:$ok, detail:$d, http:$h, time_s:($t|tonumber? // null)}]' <<<"$checks")"
  if [ "$2" = false ]; then failures="$(jq -c --arg m "$1: $3" '. + [$m]' <<<"$failures")"; fi
}
add_note() { notes="$(jq -c --arg m "$1" '. + [$m]' <<<"$notes")"; }

# fetch <path> <body-file>  ->  prints "<http_code> <time_total>"; one retry on a transport error
fetch() {
  local out
  out="$(curl -sS -o "$2" -m 20 --retry 1 --retry-delay 3 --retry-connrefused \
    -A 'lanka-monitor/1' -w '%{http_code} %{time_total}' "$BASE_URL$1" 2>/dev/null)" || out="000 0"
  echo "$out"
}

slow() { awk -v t="$1" -v max="$2" 'BEGIN { exit !(t+0 > max+0) }'; }

# ── web shell ──
read -r code t < <(fetch / "$work/web.html")
if [ "$code" != 200 ]; then
  add_check web false "HTTP $code" "$code" "$t"
elif ! grep -q '<div id="root"' "$work/web.html" || ! grep -q 'type="module"' "$work/web.html"; then
  add_check web false "HTTP 200 but not the web-v2 shell" "$code" "$t"
elif slow "$t" "$FAST_S"; then
  add_check web false "slow: ${t}s (limit ${FAST_S}s)" "$code" "$t"
else
  add_check web true "ok" "$code" "$t"
fi

# ── health endpoints ──
for pair in "v1:/v1/health" "v2:/v2/health"; do
  name="${pair%%:*}"
  path="${pair#*:}"
  read -r code t < <(fetch "$path" "$work/$name.json")
  if [ "$code" != 200 ]; then
    add_check "$name" false "HTTP $code" "$code" "$t"
  elif slow "$t" "$FAST_S"; then
    add_check "$name" false "slow: ${t}s (limit ${FAST_S}s)" "$code" "$t"
  else
    add_check "$name" true "ok" "$code" "$t"
  fi
done

# ── /v2/status ──
read -r code t < <(fetch /v2/status "$work/status.json")
status_json='null'
if [ "$code" != 200 ]; then
  add_check status false "HTTP $code" "$code" "$t"
elif ! jq -e '.payload.overall' "$work/status.json" >/dev/null 2>&1; then
  add_check status false "HTTP 200 but not a status document" "$code" "$t"
else
  status_json="$(jq -c '.payload' "$work/status.json")"
  overall="$(jq -r '.overall' <<<"$status_json")"
  if jq -e '.components' >/dev/null 2>&1 <<<"$status_json"; then
    states="$(jq -r '.components | map("\(.id)=\(.state)") | join(" ")' <<<"$status_json")"
    reasons="$(jq -r '.reasons | map(if type == "object" then .text else . end) | join("; ")' <<<"$status_json")"
    if [ "$overall" = ok ]; then
      if slow "$t" "$STATUS_S"; then
        add_check status false "slow: ${t}s (limit ${STATUS_S}s); $states" "$code" "$t"
      else
        add_check status true "overall=ok; $states" "$code" "$t"
      fi
    else
      add_check status false "overall=$overall; $states; ${reasons:-no reason given}" "$code" "$t"
    fi
  else
    add_check status true "legacy status shape (overall=$overall), not evaluated" "$code" "$t"
    add_note "/v2/status is still the pre-monitoring shape: components are not checked until the new engine is deployed"
  fi
fi

# ── TLS expiry ──
end="$(echo | openssl s_client -connect "$host:443" -servername "$host" 2>/dev/null |
  openssl x509 -noout -enddate 2>/dev/null | sed 's/^notAfter=//')"
if [ -z "$end" ]; then
  add_check tls false "could not read the certificate" "" ""
else
  if end_s="$(date -d "$end" +%s 2>/dev/null)"; then :; else end_s="$(date -j -f '%b %e %T %Y %Z' "$end" +%s 2>/dev/null || echo 0)"; fi
  days=$(((end_s - $(date +%s)) / 86400))
  if [ "$days" -le "$TLS_MIN_DAYS" ]; then
    add_check tls false "certificate expires in $days days (minimum $TLS_MIN_DAYS)" "" ""
  else
    add_check tls true "expires in $days days" "" ""
  fi
fi

ok=true
[ "$(jq 'length' <<<"$failures")" -gt 0 ] && ok=false
summary="$(jq -r 'map("- " + .name + ": " + (if .ok then "ok" else "FAIL" end) + " (" + .detail + (if .time_s then ", " + (.time_s|tostring) + " s" else "" end) + ")") | join("\n")' <<<"$checks")"

jq -n --argjson ok "$ok" --argjson failures "$failures" --argjson notes "$notes" \
  --argjson checks "$checks" --argjson status "$status_json" --arg summary "$summary" --arg at "$(date -u +%FT%TZ)" \
  '{ok:$ok, at:$at, failures:$failures, notes:$notes, checks:$checks, status:$status, summary:$summary}' >"$OUT_DIR/probe.json"

echo "$summary"
jq -r '.notes[] | "note: " + .' "$OUT_DIR/probe.json"
echo "probe ok=$ok"
