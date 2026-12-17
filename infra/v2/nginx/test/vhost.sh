#!/usr/bin/env bash
# Tests the production vhost (infra/v2/nginx/lanka-data-layer.vhost.conf) with
# the files deploy.sh installs beside it, in a throwaway nginx container:
#
#   1. `nginx -t` with stub TLS files standing in for certbot's;
#   2. the shell: `/` and an unknown SPA route return index.html with the CSP,
#      no-cache and the security headers; hashed assets are immutable; a
#      missing asset is a 404, not the shell; the gazette pages (and only
#      they) carry X-Robots-Tag: noindex, nofollow;
#   3. /v1/ and /v1/tiles/ reach the v1 upstream, /v2/ and /mcp the v2 one,
#      and /v2/ answers carry X-Robots-Tag: noindex;
#   4. port 80 redirects to https.
#
# HTTP_CONF overrides lanka-v2-http.conf, e.g. with an older commit's copy to
# check that the vhost still passes after a rollback deploy reinstalls it.
#
# Needs a built web-v2 (WEB_DIST, default web-v2/dist) so the CSP hash is the
# real one:  pnpm --filter @lanka-data-layer/web-v2 run build
#
#   infra/v2/nginx/test/vhost.sh
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
nginx_dir="$here/.."
infra="$nginx_dir/../.."
dist="${WEB_DIST:-$infra/../web-v2/dist}"
http_conf="${HTTP_CONF:-$nginx_dir/lanka-v2-http.conf}"
image="${NGINX_IMAGE:-nginx:1.27-alpine}"
name="lanka-vhost-test-$$"
port="${PORT:-18443}"
work="$(mktemp -d)"
trap 'docker rm -f "$name" >/dev/null 2>&1 || true; rm -rf "$work"' EXIT
[ -f "$dist/index.html" ] || { echo "no built web app at $dist" >&2; exit 1; }

# stand-ins for what certbot manages on the server
mkdir -p "$work/letsencrypt/live/lanka-data-layer.prabhavalabs.com" "$work/snippets"
openssl req -x509 -newkey rsa:2048 -nodes -days 1 -subj "/CN=lanka-data-layer.prabhavalabs.com" \
  -keyout "$work/letsencrypt/live/lanka-data-layer.prabhavalabs.com/privkey.pem" \
  -out "$work/letsencrypt/live/lanka-data-layer.prabhavalabs.com/fullchain.pem" 2>/dev/null
: >"$work/letsencrypt/options-ssl-nginx.conf"
openssl dhparam -out "$work/letsencrypt/ssl-dhparams.pem" 2048 2>/dev/null

# generated exactly as deploy.sh does
node "$nginx_dir/csp.mjs" "$dist/index.html" >"$work/snippets/lanka-v2-csp.conf"
echo "server 127.0.0.1:9601;" >"$work/lanka-v2-upstream.conf"

cat >"$work/nginx.conf" <<'EOF'
worker_processes 1;
error_log /dev/stderr warn;
pid /tmp/nginx.pid;
events {}
http {
  access_log off;
  include /etc/nginx/conf.d/lanka-data-layer-limits.conf;
  include /etc/nginx/conf.d/lanka-v2-http.conf;
  include /etc/nginx/sites-enabled/lanka-data-layer;
  # stub v1 (8600) and v2 (9601) upstreams
  server {
    listen 127.0.0.1:8600;
    location / { default_type text/plain; return 200 "v1 $request_uri"; }
  }
  server {
    listen 127.0.0.1:9601;
    location / { default_type text/plain; return 200 "v2 $request_uri"; }
  }
}
EOF

mounts=(-v "$work/nginx.conf:/etc/nginx/nginx.conf:ro"
        -v "$infra/nginx/lanka-data-layer-limits.conf:/etc/nginx/conf.d/lanka-data-layer-limits.conf:ro"
        -v "$http_conf:/etc/nginx/conf.d/lanka-v2-http.conf:ro"
        -v "$nginx_dir/lanka-v2-headers.conf:/etc/nginx/snippets/lanka-v2-headers.conf:ro"
        -v "$nginx_dir/lanka-v2.conf:/etc/nginx/snippets/lanka-v2-locations.conf:ro"
        -v "$work/snippets/lanka-v2-csp.conf:/etc/nginx/snippets/lanka-v2-csp.conf:ro"
        -v "$work/lanka-v2-upstream.conf:/etc/nginx/lanka-v2-upstream.conf:ro"
        -v "$nginx_dir/lanka-data-layer.vhost.conf:/etc/nginx/sites-enabled/lanka-data-layer:ro"
        -v "$work/letsencrypt:/etc/letsencrypt:ro"
        -v "$dist:/opt/lanka-data-layer/web-v2-dist:ro")

echo "== nginx -t ($image)"
docker run --rm "${mounts[@]}" "$image" nginx -t

docker run -d --name "$name" -p "127.0.0.1:$port:443" -p "127.0.0.1:$((port + 1)):80" "${mounts[@]}" "$image" >/dev/null
base="https://127.0.0.1:$port"
host="lanka-data-layer.prabhavalabs.com"
curl() { command curl -sSk --resolve "$host:$port:127.0.0.1" "$@"; }
curl -o /dev/null --retry 30 --retry-connrefused --retry-all-errors --retry-max-time 30 "https://$host:$port/" || true

fail=0
check() { if eval "$2"; then echo "ok   $1"; else echo "FAIL $1"; fail=1; fi; }
hdr() { curl -D - -o /dev/null "$@" | tr -d '\r'; }
url() { printf 'https://%s:%s%s' "$host" "$port" "$1"; }

echo "== shell"
check "/ is the app" 'curl "$(url /)" | grep -q "<div id=\"root\">"'
check "/ has the CSP" 'hdr "$(url /)" | grep -qi "^content-security-policy: default-src .self.; script-src .self. .wasm-unsafe-eval. .sha256-"'
check "/ is no-cache" 'hdr "$(url /)" | grep -qi "^cache-control: no-cache"'
check "/ is nosniff" 'hdr "$(url /)" | grep -qi "^x-content-type-options: nosniff"'
check "an SPA route falls back to the shell" '[ "$(curl -o /dev/null -w %{http_code} "$(url /explore/some/route)")" = 200 ]'
check "the SPA route carries the CSP too" 'hdr "$(url /government)" | grep -qi "^content-security-policy:"'
asset="$(cd "$dist/assets" && ls -- *.js | head -1)"
check "hashed assets are immutable" 'hdr "$(url "/assets/$asset")" | grep -qi "^cache-control: public, max-age=31536000, immutable"'
check "a missing asset is 404, not the shell" '[ "$(curl -o /dev/null -w %{http_code} "$(url /assets/nope.js)")" = 404 ]'
check "robots.txt is served" 'curl "$(url /robots.txt)" | grep -q "Disallow: /v2/"'

echo "== noindex on the gazette pages"
check "/gazettes is noindex" 'hdr "$(url /gazettes)" | grep -qi "^x-robots-tag: noindex, nofollow$"'
check "/gazettes?doc= is noindex" 'hdr "$(url "/gazettes?doc=gze-2516-21")" | grep -qi "^x-robots-tag: noindex, nofollow$"'
check "/Gazettes is noindex" 'hdr "$(url /Gazettes)" | grep -qi "^x-robots-tag: noindex, nofollow$"'
check "/GAZETTES is noindex" 'hdr "$(url /GAZETTES)" | grep -qi "^x-robots-tag: noindex, nofollow$"'
check "/gazettes/ is noindex" 'hdr "$(url /gazettes/)" | grep -qi "^x-robots-tag: noindex, nofollow$"'
check "/gazettes keeps the CSP" 'hdr "$(url /gazettes)" | grep -qi "^content-security-policy:"'
check "/gazettes keeps nosniff" 'hdr "$(url /gazettes)" | grep -qi "^x-content-type-options: nosniff"'
check "/gazettes keeps no-cache" 'hdr "$(url /gazettes)" | grep -qi "^cache-control: no-cache"'
check "/ is not noindex" '! hdr "$(url /)" | grep -qi "^x-robots-tag"'
check "/data is not noindex" '! hdr "$(url /data)" | grep -qi "^x-robots-tag"'
check "/area/LK11 is not noindex" '! hdr "$(url /area/LK11)" | grep -qi "^x-robots-tag"'
check "/gazetteer is not noindex" '! hdr "$(url /gazetteer)" | grep -qi "^x-robots-tag"'
check "robots.txt does not block /gazettes" '! curl "$(url /robots.txt)" | grep -qi "^disallow: /gazettes"'

echo "== API routing"
check "/v1/ reaches the v1 upstream" '[ "$(curl "$(url /v1/health)")" = "v1 /v1/health" ]'
check "/v1/tiles/ reaches the v1 upstream" '[ "$(curl "$(url /v1/tiles/x.pmtiles)")" = "v1 /v1/tiles/x.pmtiles" ]'
check "/v2/ reaches the v2 upstream" '[ "$(curl "$(url /v2/health)")" = "v2 /v2/health" ]'
check "/v2/ is noindex" 'hdr "$(url /v2/catalog)" | grep -qi "^x-robots-tag: noindex"'
check "/mcp reaches the v2 upstream" 'curl -X POST "$(url /mcp)" | grep -q "^v2 /mcp"'
check "/v1/ is not marked noindex" '! hdr "$(url /v1/health)" | grep -qi "^x-robots-tag"'

echo "== port 80"
code="$(command curl -sS -o /dev/null -w '%{http_code}' -H "Host: $host" "http://127.0.0.1:$((port + 1))/v2/health")"
check "http redirects to https" '[ "$code" = 301 ]'

exit $fail
