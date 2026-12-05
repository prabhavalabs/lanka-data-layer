#!/usr/bin/env bash
# Tests the real infra/v2/nginx/lanka-v2.conf in nginx (Docker, pinned image):
#
#   1. `nginx -t` on the real files (lanka-v2-http.conf at http level,
#      lanka-v2.conf and lanka-v2-headers.conf in a server block);
#   2. a stub upstream answers every request with
#      `Cache-Control: public, max-age=3600` and a per-response timestamp:
#      /v2/ responses are stored (second GET is a HIT with the same body),
#      /app/ responses never are (new body every time, no cache file whose
#      key is an /app/ URL);
#   3. X-Forwarded-For reaches the upstream with the client address last;
#   4. the snapshot write has its own rate zone (429 past the burst);
#   5. /v2/ and /app/ answers carry X-Robots-Tag: noindex and nosniff.
#
# Optional: UPSTREAM=host.docker.internal:8628 proxies to a running
# `lanka serve` instead of the stub (checks 1, 2 for /app/ and 3 only).
#
#   infra/v2/nginx/test/run.sh
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
conf="${CONF:-$here/../lanka-v2.conf}"
image="${NGINX_IMAGE:-nginx:1.27-alpine}"
port="${PORT:-18628}"
name="lanka-nginx-test-$$"
upstream="${UPSTREAM:-127.0.0.1:9000}"
work="$(mktemp -d)"
trap 'docker rm -f "$name" >/dev/null 2>&1 || true; rm -rf "$work"' EXIT

http_conf="${HTTP_CONF:-$here/../lanka-v2-http.conf}"
headers_conf="${HEADERS_CONF:-$here/../lanka-v2-headers.conf}"

cat >"$work/nginx.conf" <<EOF
worker_processes 1;
error_log /dev/stderr warn;
pid /tmp/nginx.pid;
events {}
http {
  access_log off;
  include /etc/nginx/lanka-v2-http.conf;
  server {
    listen 8080;
    include /etc/nginx/lanka-v2.conf;
  }
  # stub upstream: every response asks to be cached
  server {
    listen 9000;
    location / {
      default_type application/json;
      add_header Cache-Control "public, max-age=3600" always;
      return 200 '{"uri":"\$request_uri","method":"\$request_method","t":"\$msec\$request_id","xff":"\$http_x_forwarded_for","rid":"\$http_x_request_id"}';
    }
  }
}
EOF
echo "server $upstream;" >"$work/upstream.conf"

mounts=(-v "$work/nginx.conf:/etc/nginx/nginx.conf:ro"
        -v "$conf:/etc/nginx/lanka-v2.conf:ro"
        -v "$http_conf:/etc/nginx/lanka-v2-http.conf:ro"
        -v "$headers_conf:/etc/nginx/snippets/lanka-v2-headers.conf:ro"
        -v "$work/upstream.conf:/etc/nginx/lanka-v2-upstream.conf:ro")

echo "== nginx -t ($image)"
docker run --rm "${mounts[@]}" "$image" nginx -t

docker run -d --name "$name" --add-host host.docker.internal:host-gateway \
  -p "127.0.0.1:$port:8080" "${mounts[@]}" "$image" >/dev/null
base="http://127.0.0.1:$port"
# readiness: curl's own retry on refused connections (no sleep)
curl -fsS -o /dev/null --retry 30 --retry-connrefused --retry-all-errors --retry-max-time 30 "$base/v2/health" \
  || curl -sS -o /dev/null --retry 30 --retry-connrefused --retry-max-time 30 "$base/v2/health"

fail=0
check() { if eval "$2"; then echo "ok   $1"; else echo "FAIL $1"; fail=1; fi; }
hdr() { curl -sS -D - -o /dev/null "$@" | tr -d '\r'; }
body() { curl -sS "$@"; }

if [ "$upstream" = "127.0.0.1:9000" ]; then
  echo "== /v2/ is cached (control)"
  a="$(body "$base/v2/catalog?x=1")"; b="$(body "$base/v2/catalog?x=1")"
  check "/v2 second GET returns the stored body" '[ "$a" = "$b" ]'
  check "/v2 second GET is X-Cache: HIT" 'hdr "$base/v2/catalog?x=1" | grep -qi "^x-cache: HIT"'

  echo "== headers"
  check "/v2/ is noindex" 'hdr "$base/v2/catalog?x=1" | grep -qi "^x-robots-tag: noindex"'
  check "/v2/health is noindex" 'hdr "$base/v2/health" | grep -qi "^x-robots-tag: noindex"'
  check "/v2/ is nosniff" 'hdr "$base/v2/catalog?x=1" | grep -qi "^x-content-type-options: nosniff"'
  check "/app/ is noindex" 'hdr "$base/app/v1/maps/ms_0123456789abcdef" | grep -qi "^x-robots-tag: noindex"'

  echo "== /app/ is never stored"
  for path in /app/v1/maps/ms_0123456789abcdef /app/v1/maps/ms_0123456789abcdef/resolved /app/v1/maps/ms_0123456789abcdef/package; do
    a="$(body "$base$path")"; b="$(body "$base$path")"; c="$(body "$base$path")"
    check "GET $path: a new upstream response every time" '[ "$a" != "$b" ] && [ "$b" != "$c" ]'
    check "GET $path: no X-Cache status" '! hdr "$base$path" | grep -qi "^x-cache:"'
  done
  a="$(body -X POST -H 'content-type: application/json' -d '{}' "$base/app/v1/maps/resolve")"
  b="$(body -X POST -H 'content-type: application/json' -d '{}' "$base/app/v1/maps/resolve")"
  check "POST /app/v1/maps/resolve: never served from cache" '[ "$a" != "$b" ]'
  keys="$(docker exec "$name" sh -c 'find /var/cache/nginx/lanka-v2 -type f -exec grep -ah "^KEY: " {} + 2>/dev/null' || true)"
  check "the cache holds /v2 entries" 'printf "%s\n" "$keys" | grep -q "/v2/"'
  check "the cache holds no /app/ entry" '! printf "%s\n" "$keys" | grep -q "/app/"'

  echo "== client address"
  x="$(body -H 'X-Forwarded-For: 10.1.1.1' "$base/app/v1/maps/ms_0123456789abcdef")"
  check "X-Forwarded-For ends with the address nginx saw" 'printf "%s" "$x" | grep -Eq "\"xff\":\"10\.1\.1\.1, [0-9.]+\""'

  echo "== snapshot rate zone"
  codes=""
  for _ in $(seq 1 12); do
    codes="$codes $(curl -sS -o /dev/null -w '%{http_code}' -X POST -H 'content-type: application/json' -d '{}' "$base/app/v1/maps/snapshots")"
  done
  echo "     codes:$codes"
  check "past the burst the snapshot write is 429" 'printf "%s" "$codes" | grep -q 429'
  check "the burst itself passes" 'printf "%s" "$codes" | grep -q 200'
  code="$(curl -sS -o /dev/null -w '%{http_code}' "$base/app/v1/maps/ms_0123456789abcdef")"
  check "other /app/ routes keep their own zone (200)" '[ "$code" = 200 ]'
  limited="$(curl -sS -D - -X POST -H 'content-type: application/json' -d '{}' "$base/app/v1/maps/snapshots")"
  check "a 429 is an RFC 9457 problem (ADR 0030)" 'printf "%s" "$limited" | grep -qi "^content-type: application/problem+json"'
  check "the 429 problem carries code and request_id" 'printf "%s" "$limited" | grep -q "\"code\":\"rate_limited\",\"request_id\":\"[0-9a-f]\{32\}\""'
  check "the 429 sends X-Request-Id and Retry-After" 'printf "%s" "$limited" | grep -qi "^x-request-id: [0-9a-f]\{32\}" && printf "%s" "$limited" | grep -qi "^retry-after: 1"'
  echo "== request id reaches the engine"
  check "X-Request-Id is sent upstream" 'body "$base/v2/rid-check" | grep -q "\"rid\":\"[0-9a-f]\{32\}\""'
  echo "== site-root files are never the SPA shell"
  code="$(curl -sS -o /dev/null -w '%{http_code}' "$base/install.sh")"
  check "a missing /install.sh is 404" '[ "$code" = 404 ]'
  code="$(curl -sS -o /dev/null -w '%{http_code}' "$base/nothing-here.parquet")"
  check "a missing root file is 404" '[ "$code" = 404 ]'
  code="$(curl -sS -o /dev/null -w '%{http_code}' "$base/downloads/census.parquet")"
  check "/downloads/ is 404" '[ "$code" = 404 ]'
  check "bare /v2 reaches the engine" 'body "$base/v2" | grep -q "\"uri\":\"/v2\""'
  llms="$(body "$base/llms.txt")"
  check "/llms.txt is proxied to /v2/llms.txt" 'printf "%s" "$llms" | grep -q "\"uri\":\"/v2/llms.txt\""'
else
  echo "== real upstream $upstream"
  for path in /app/v1/openapi.json /app/v1/maps/ms_0123456789abcdef; do
    check "GET $path: no X-Cache status" '! hdr "$base$path" | grep -qi "^x-cache:"'
  done
  body "$base/v2/health" >/dev/null; body "$base/v2/catalog" >/dev/null
  keys="$(docker exec "$name" sh -c 'find /var/cache/nginx/lanka-v2 -type f -exec grep -ah "^KEY: " {} + 2>/dev/null' || true)"
  check "the cache holds no /app/ entry" '! printf "%s\n" "$keys" | grep -q "/app/"'
fi

exit $fail
