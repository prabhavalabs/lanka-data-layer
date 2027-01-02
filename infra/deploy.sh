#!/usr/bin/env bash
# Server-side deploy: run on the VPS as /opt/lanka-data-layer/infra/deploy.sh.
# Normally started by scripts/ship.sh from the developer's machine, which has
# run every check, built everything and uploaded it (LANKA_SHIP, below). The
# manual GitHub workflow (deploy.yml) runs it without LANKA_SHIP:
#
#   LANKA_SHIP=/srv/lanka/ship/<sha> bash infra/deploy.sh <sha>   # scripts/ship.sh
#   bash infra/deploy.sh            # origin/main
#   bash infra/deploy.sh <sha>      # a specific commit (this is the rollback)
#   LANKA_BUILD_LOCAL=1 bash infra/deploy.sh [ref]   # EMERGENCY: build on this host
#
# Steps:
#   1. reset the checkout to origin/<branch> (or the given commit)
#   2. build both web bundles in a throwaway node container
#      (v1 -> web-dist, v2 -> web-v2-dist)
#   3. rebuild and restart the v1 API (127.0.0.1:8600)
#   4. v2, only when /etc/lanka/v2.env exists (infra/v2/bootstrap.sh makes it):
#      pull ghcr.io/prabhavalabs/{lanka,lanka-worker,lanka-tools}:<12-char sha>
#      (built and pushed by the `images` job of the GitHub workflow, which the
#      deploy job waits for; nothing is compiled here), install the nginx
#      include files, and run infra/v2/deploy.sh (migrate, blue/green switch,
#      worker restart). The pull happens BEFORE anything is changed, so a
#      commit without images stops the deploy early.
#   5. keep the 3 newest images of each v2 repository
#
# LANKA_BUILD_LOCAL=1 is the emergency fallback for when GHCR or the images
# job is unavailable: it builds lanka:<sha>, lanka-worker:<sha> and
# lanka-tools:<sha> on this host as before. It is never chosen automatically.
#
# LANKA_SHIP=<dir> holds the web bundles (web/, web-v2/) and, when the engine
# changed, its Linux binaries (bin/): the bundles are published as they are
# and the images are lanka-base:<name> plus the new binary, so nothing is
# compiled or pulled here. An existing lanka:<sha> is reused (a rollback).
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
GHCR=${GHCR:-ghcr.io/prabhavalabs}
BUILD_LOCAL=${LANKA_BUILD_LOCAL:-0}
SHIP=${LANKA_SHIP:-}
# BuildKit cache records that belong to lanka's own builds: the cargo-chef
# and cargo steps (-p lanka-cli, -p lanka-extractd) and the cache mounts with
# the explicit ids lanka-cargo-registry and lanka-cargo-git. `docker builder
# prune` is host-wide; this regex (a `description~=` filter) is what keeps a
# prune to these records. Never prune the cache without it.
LANKA_CACHE_RE='(lanka-cli|lanka-extractd|lanka-cargo-)'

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
  log "building $repo:$tag LOCALLY (emergency path, 3 cargo jobs)"
  DOCKER_BUILDKIT=1 docker build -f "$dockerfile" -t "$repo:$tag" \
    --build-arg "GIT_REV=$tag" --build-arg CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-3}" "$@" engine
}

# pull_images SHA: fetch the three images CI pushed. Fails early (nothing has
# been changed yet) when one is missing, with the way out spelled out.
pull_images() (
  local sha=$1 name
  # A plain assignment, not a `VAR=x source` prefix: bash discards a prefix
  # assignment when `source` returns, and compose.sh's functions read it later.
  # shellcheck disable=SC2034  # read by the sourced compose.sh
  ENV_FILE=$V2_ENV
  # shellcheck source=v2/compose.sh
  source "$REPO_DIR/infra/v2/compose.sh"
  registry_auth
  for name in lanka lanka-worker lanka-tools; do
    log "pulling $GHCR/$name:$sha"
    if ! docker pull -q "$GHCR/$name:$sha" >/dev/null; then
      log "cannot pull $GHCR/$name:$sha. Either the images job for this commit has not finished (or failed),"
      log "or this host may not read the package (see docs/architecture-v2/07-operations.md 9.5)."
      log "Emergency only: LANKA_BUILD_LOCAL=1 bash infra/deploy.sh $sha builds on this host."
      exit 1
    fi
  done
)

# runtime_hash: what the runtime images are made of. A thin image may only be
# built on a base from the same Dockerfiles.
runtime_hash() { cat "$REPO_DIR/infra/v2/Dockerfile" "$REPO_DIR/infra/v2/tools.Dockerfile" | sha256sum | cut -c1-16; }

# tag_bases SHA: remember the full images GitHub built as the bases of the
# next thin ones.
tag_bases() {
  local name
  for name in lanka lanka-worker lanka-tools; do docker tag "$GHCR/$name:$1" "lanka-base:$name"; done
  runtime_hash >/etc/lanka/image-base
}

# ship_images SHA: lanka:<sha>, lanka-worker:<sha> and lanka-tools:<sha> from
# the uploaded binaries. Fails before anything on the host has been changed.
ship_images() {
  local sha=$1 name bin
  for name in lanka lanka-worker lanka-tools; do
    if docker image inspect "$name:$sha" >/dev/null 2>&1; then log "image $name:$sha exists"; continue; fi
    if [[ $(cat /etc/lanka/image-base 2>/dev/null) != "$(runtime_hash)" ]]; then
      log "the runtime images (infra/v2/Dockerfile, tools.Dockerfile) changed: run the Deploy workflow on GitHub once"
      return 1
    fi
    if [[ $name == lanka-tools ]]; then bin=lanka-extractd; else bin=lanka; fi
    [[ -f $SHIP/bin/$bin ]] || { log "no $SHIP/bin/$bin and no image $name:$sha"; return 1; }
    log "image $name:$sha"
    docker build -q -f infra/v2/ship.Dockerfile -t "$name:$sha" --build-arg "BASE=lanka-base:$name" \
      --build-arg "BIN=$bin" --build-arg "GIT_REV=$sha" "$SHIP/bin" >/dev/null || return 1
  done
  # the binary starts in its image: a wrong build stops here, not in production
  docker run --rm --network none "lanka:$sha" --version && docker run --rm --network none "lanka-worker:$sha" --version
}

# prune_lanka_cache [UNTIL]: remove lanka's BuildKit cache records (see
# LANKA_CACHE_RE), only those, optionally only ones older than UNTIL (24h,
# 168h ...). Other projects' cache on this shared host is never matched.
prune_lanka_cache() {
  local args=(-f --filter "description~=$LANKA_CACHE_RE")
  [[ -z ${1:-} ]] || args+=(--filter "until=$1")
  docker builder prune "${args[@]}" >/dev/null 2>&1 || true
}

# prune_images REPO SHA: keep the newest KEEP_IMAGES tags (docker lists newest
# first), and always SHA and every commit still under the ship directory (the
# ones scripts/ship.sh --rollback offers). Docker orders by when an image was
# built, not tagged: a deploy that reuses an old image puts the live tag last.
prune_images() {
  local repo=$1 sha=$2 tag
  # grep exits 1 when a repository has no images left; under pipefail that would
  # end the deploy after a successful switch, so an empty list is not an error.
  docker images "$repo" --format '{{.Tag}}' | { grep -v '^<none>$' || true; } | tail -n +"$((KEEP_IMAGES + 1))" |
    while read -r tag; do
      if [[ $tag == "$sha" || ( -n $SHIP && -d ${SHIP%/*}/$tag ) ]]; then continue; fi
      docker rmi "$repo:$tag" >/dev/null 2>&1 || true
    done
}

deploy_v2() {
  local sha=$1
  sync_nginx

  if [[ -n $SHIP ]]; then
    log "v2: migrate and blue/green switch (shipped images)"
    LANKA_IMAGE=lanka:$sha LANKA_WORKER_IMAGE=lanka-worker:$sha LANKA_TOOLS_IMAGE=lanka-tools:$sha \
      LANKA_GIT_REV=$sha ENV_FILE=$V2_ENV bash infra/v2/deploy.sh local
  elif [[ $BUILD_LOCAL == 1 ]]; then
    log "LANKA_BUILD_LOCAL=1: building the images on this host (emergency path)"
    build_image lanka "$sha" infra/v2/Dockerfile --target serve
    build_image lanka-worker "$sha" infra/v2/Dockerfile --target worker
    build_image lanka-tools "$sha" infra/v2/tools.Dockerfile
    log "v2: migrate and blue/green switch (local images)"
    LANKA_IMAGE=lanka:$sha LANKA_WORKER_IMAGE=lanka-worker:$sha LANKA_TOOLS_IMAGE=lanka-tools:$sha \
      LANKA_GIT_REV=$sha ENV_FILE=$V2_ENV bash infra/v2/deploy.sh local
  else
    log "v2: migrate and blue/green switch (images from $GHCR)"
    LANKA_IMAGE=$GHCR/lanka:$sha LANKA_WORKER_IMAGE=$GHCR/lanka-worker:$sha LANKA_TOOLS_IMAGE=$GHCR/lanka-tools:$sha \
      LANKA_GIT_REV=$sha ENV_FILE=$V2_ENV bash infra/v2/deploy.sh "$sha"
    tag_bases "$sha"
  fi

  local colour port
  colour=$(cat /etc/lanka/serve-colour 2>/dev/null || echo blue)
  if [[ $colour == green ]]; then port=$(v2_env LANKA_SERVE_GREEN_PORT 8611); else port=$(v2_env LANKA_SERVE_PORT 8601); fi
  log "v2 health ($colour, 127.0.0.1:$port)"
  curl -fsS --retry 15 --retry-all-errors --retry-delay 2 "http://127.0.0.1:$port/v2/health" >/dev/null

  for repo in "$GHCR/lanka" "$GHCR/lanka-worker" "$GHCR/lanka-tools" lanka lanka-worker lanka-tools; do prune_images "$repo" "$sha"; done
  # Nothing is compiled on this host any more, so a routine deploy leaves no
  # build cache. After an emergency local build keep a week of lanka's own
  # cache for the next one and drop the rest; only lanka's records match.
  if [[ $BUILD_LOCAL == 1 ]]; then prune_lanka_cache 168h; fi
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

  # v2 images first: when they are missing nothing on the host has been changed
  if [[ -n $SHIP ]]; then
    [[ -f $SHIP/web/index.html && -f $SHIP/web-v2/index.html ]] || { log "no web bundles in $SHIP"; exit 1; }
    ship_images "$sha" || exit 1
  elif [[ -f $V2_ENV && $BUILD_LOCAL != 1 ]]; then pull_images "$sha" || exit 1; fi

  if [[ -n $SHIP ]]; then
    mkdir -p web/dist web-v2/dist
    rsync -a --delete "$SHIP/web/" web/dist/
    rsync -a --delete "$SHIP/web-v2/" web-v2/dist/
  else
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
  fi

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
