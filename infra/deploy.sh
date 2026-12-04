#!/usr/bin/env bash
# Server-side deploy: run on the VPS as /opt/lanka-data-layer/infra/deploy.sh.
# Invoked by the GitHub Actions workflow on every merge to main, and safe to
# run by hand:
#
#   bash infra/deploy.sh            # origin/main
#   bash infra/deploy.sh <sha>      # a specific commit (this is the rollback)
#
# Steps:
#   1. reset the checkout to origin/<branch> (or the given commit)
#   2. build both web bundles in a throwaway node container
#      (v1 -> web-dist, v2 -> web-v2-dist)
#   3. rebuild and restart the v1 API (127.0.0.1:8600)
#   4. v2, only when /etc/lanka/v2.env exists (infra/v2/bootstrap.sh makes it):
#      install the nginx include files, build the lanka, lanka-worker and
#      lanka-tools images tagged with the commit, and run
#      infra/v2/deploy.sh local (migrate, blue/green switch, worker restart)
#   5. keep the 3 newest images of each v2 repository
#
# Deploys CODE only: data (the database, the store) is never touched here
# (see infra/README.md and docs/architecture-v2/07-operations.md).
#
# Everything is inside main() so that `git reset` replacing this very file
# cannot change the script bash is in the middle of reading.
set -euo pipefail

REPO_DIR=${REPO_DIR:-/opt/lanka-data-layer}
V2_ENV=${V2_ENV:-/etc/lanka/v2.env}
NGINX_DIR=${NGINX_DIR:-/etc/nginx}
KEEP_IMAGES=${KEEP_IMAGES:-3}

log() { printf '==> %s\n' "$*"; }
# v2_env NAME DEFAULT: a value from the v2 env file (never printed).
v2_env() { local v; v=$({ grep -E "^$1=" "$V2_ENV" 2>/dev/null || true; } | tail -1 | cut -d= -f2-); printf '%s' "${v:-$2}"; }

# install_file SRC DEST: copy when different, keeping DEST.lanka-bak of the
# previous version for sync_nginx's rollback. Returns 0 when it changed DEST.
install_file() {
  local src=$1 dest=$2
  if [[ -f $dest ]] && cmp -s "$src" "$dest"; then return 1; fi
  if [[ -f $dest ]]; then cp -p "$dest" "$dest.lanka-bak"; else : >"$dest.lanka-new"; fi
  install -m 0644 "$src" "$dest.tmp" && mv "$dest.tmp" "$dest"
  return 0
}

# Put the v2 nginx pieces in place and reload nginx, or put everything back.
# The vhost itself (TLS, certbot) is NOT touched here: it is swapped by hand
# once (07-operations.md section 9). Until then these files are unused.
sync_nginx() {
  command -v nginx >/dev/null 2>&1 || { log "nginx not installed here: skipping nginx files"; return 0; }
  local nx=$REPO_DIR/infra/v2/nginx csp changed=0
  csp=$(mktemp)
  # the CSP carries the hash of the inline script in the freshly built index.html
  docker run --rm -v "$REPO_DIR":/repo:ro -w /repo node:22-slim \
    node infra/v2/nginx/csp.mjs web-v2/dist/index.html >"$csp"

  mkdir -p "$NGINX_DIR/snippets" /var/cache/nginx/lanka-v2
  chown www-data:www-data /var/cache/nginx/lanka-v2 2>/dev/null || true
  if [[ ! -f $NGINX_DIR/lanka-v2-upstream.conf ]]; then
    printf 'server 127.0.0.1:%s;\n' "$(v2_env LANKA_SERVE_PORT 8601)" >"$NGINX_DIR/lanka-v2-upstream.conf"
    : >"$NGINX_DIR/lanka-v2-upstream.conf.lanka-new"
    changed=1
  fi
  install_file "$nx/lanka-v2-http.conf" "$NGINX_DIR/conf.d/lanka-v2-http.conf" && changed=1
  install_file "$nx/lanka-v2-headers.conf" "$NGINX_DIR/snippets/lanka-v2-headers.conf" && changed=1
  install_file "$nx/lanka-v2.conf" "$NGINX_DIR/snippets/lanka-v2-locations.conf" && changed=1
  install_file "$csp" "$NGINX_DIR/snippets/lanka-v2-csp.conf" && changed=1
  rm -f "$csp"

  local f
  if (( changed )); then
    if nginx -t 2>/dev/null; then
      log "nginx files updated: reloading"
      nginx -s reload
    else
      log "nginx -t FAILED with the new files: restoring the previous ones"
      for f in "$NGINX_DIR/conf.d/lanka-v2-http.conf" "$NGINX_DIR"/snippets/lanka-v2-{headers,locations,csp}.conf "$NGINX_DIR/lanka-v2-upstream.conf"; do
        if [[ -f $f.lanka-bak ]]; then mv "$f.lanka-bak" "$f"
        elif [[ -f $f.lanka-new ]]; then rm -f "$f"; fi
        rm -f "$f.lanka-new"
      done
      nginx -t || true
      exit 1
    fi
  fi
  for f in "$NGINX_DIR/conf.d/lanka-v2-http.conf" "$NGINX_DIR"/snippets/lanka-v2-{headers,locations,csp}.conf "$NGINX_DIR/lanka-v2-upstream.conf"; do
    rm -f "$f.lanka-bak" "$f.lanka-new"
  done
}

# build_image REPO TAG DOCKERFILE [extra docker build args...]: skipped when
# the tag already exists, so redeploying a commit (a rollback) is quick.
build_image() {
  local repo=$1 tag=$2 dockerfile=$3
  shift 3
  if docker image inspect "$repo:$tag" >/dev/null 2>&1; then
    log "image $repo:$tag exists"
    return 0
  fi
  log "building $repo:$tag (BuildKit cache, 3 cargo jobs)"
  DOCKER_BUILDKIT=1 docker build -f "$dockerfile" -t "$repo:$tag" \
    --build-arg "GIT_REV=$tag" --build-arg CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-3}" "$@" engine
}

# prune_images REPO: keep the newest KEEP_IMAGES tags (docker lists newest
# first). A tag in use by a container is not removed (rmi refuses).
prune_images() {
  local repo=$1 tag
  docker images "$repo" --format '{{.Tag}}' | grep -v '^<none>$' | tail -n +"$((KEEP_IMAGES + 1))" |
    while read -r tag; do docker rmi "$repo:$tag" >/dev/null 2>&1 || true; done
}

deploy_v2() {
  local sha=$1
  sync_nginx

  build_image lanka "$sha" infra/v2/Dockerfile --target serve
  build_image lanka-worker "$sha" infra/v2/Dockerfile --target worker
  build_image lanka-tools "$sha" infra/v2/tools.Dockerfile

  log "v2: migrate and blue/green switch"
  LANKA_IMAGE=lanka:$sha LANKA_WORKER_IMAGE=lanka-worker:$sha LANKA_TOOLS_IMAGE=lanka-tools:$sha \
    LANKA_GIT_REV=$sha ENV_FILE=$V2_ENV bash infra/v2/deploy.sh local

  local colour port
  colour=$(cat /etc/lanka/serve-colour 2>/dev/null || echo blue)
  if [[ $colour == green ]]; then port=$(v2_env LANKA_SERVE_GREEN_PORT 8611); else port=$(v2_env LANKA_SERVE_PORT 8601); fi
  log "v2 health ($colour, 127.0.0.1:$port)"
  curl -fsS --retry 15 --retry-all-errors --retry-delay 2 "http://127.0.0.1:$port/v2/health" >/dev/null

  for repo in lanka lanka-worker lanka-tools; do prune_images "$repo"; done
  # build cache: keep a bounded amount (the cargo registry and target caches
  # make the next build incremental)
  docker builder prune -f --keep-storage 10GB >/dev/null 2>&1 || true
}

main() {
  local ref=${1:-main}
  cd "$REPO_DIR"

  log "Updating to $ref"
  if [[ $ref =~ ^[0-9a-f]{7,40}$ ]]; then
    git fetch origin
    git reset --hard "$ref"
  else
    git fetch origin "$ref"
    git reset --hard "origin/$ref"
  fi
  local sha
  sha=$(git rev-parse --short=12 HEAD)

  log "Building web bundles (throwaway node container)"
  docker run --rm \
    -v "$REPO_DIR":/repo -w /repo \
    -e CI=1 \
    node:22-slim \
    sh -c "corepack enable && corepack prepare pnpm@10.0.0 --activate \
      && pnpm install --frozen-lockfile \
      && pnpm --filter ./packages/admin --filter ./packages/postal \
         --filter ./packages/electoral --filter ./packages/census run build \
      && pnpm --filter @lanka-data-layer/web run build \
      && pnpm --filter @lanka-data-layer/web-v2 run build"

  log "Publishing static bundles"
  mkdir -p web-dist web-v2-dist
  rsync -a --delete web/dist/ web-dist/
  rsync -a --delete web-v2/dist/ web-v2-dist/

  log "Building and starting the v1 API"
  docker compose -f infra/docker-compose.yml build api
  docker compose -f infra/docker-compose.yml up -d api

  log "v1 health check"
  curl -fsS --retry 15 --retry-all-errors --retry-delay 2 http://127.0.0.1:8600/v1/health >/dev/null

  if [[ -f $V2_ENV ]]; then
    deploy_v2 "$sha"
  else
    log "v2 skipped: $V2_ENV not found (run infra/v2/bootstrap.sh to enable it)"
  fi
  log "Deploy OK: $sha"
}

main "$@"
exit
