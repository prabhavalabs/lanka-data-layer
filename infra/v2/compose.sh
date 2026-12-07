#!/usr/bin/env bash
# infra/v2/compose.sh <docker compose args...>: `docker compose` for the v2
# stack with the right files and env file, so an operator never has to
# remember them.
#
#   infra/v2/compose.sh ps
#   infra/v2/compose.sh logs -f --tail 100 worker
#
# Files: docker-compose.yml, plus docker-compose.prod.yml when LANKA_PROD=1
# (in the env file or the environment: the production host sets it).
# Environment: ENV_FILE (default /etc/lanka/v2.env, else infra/v2/.env).
# deploy.sh, bootstrap.sh and set-archive-token.sh source this file for
# `compose`, `registry_auth` and `deployed_images`; they do not run it as a
# command. Sourcing does NOT call `deployed_images` automatically: callers must
# either export LANKA_*_IMAGE themselves or call `deployed_images` before
# `compose up` / `compose run` (and pass `--no-build` to `compose up`).
set -euo pipefail

LANKA_V2_DIR=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
ENV_FILE=${ENV_FILE:-/etc/lanka/v2.env}
[[ -f $ENV_FILE ]] || ENV_FILE=$LANKA_V2_DIR/.env

# env_get NAME: the last NAME=value line of the env file (empty when absent).
env_get() { { grep -E "^$1=" "$ENV_FILE" 2>/dev/null || true; } | tail -1 | cut -d= -f2-; }

# registry_auth: when the env file has LANKA_GHCR_USER and LANKA_GHCR_TOKEN (a
# token with read:packages), log in to ghcr.io for this process and its
# children, in a private docker config dir (LANKA_DOCKER_CONFIG, default
# /etc/lanka/docker) so the host's own ~/.docker/config.json, which other
# projects on this server rely on, is never rewritten. The token is read from
# the file and sent to `docker login` on stdin: never printed, never an
# argument. Without them nothing changes: pulls use the host's existing
# login or, for a public package, none.
registry_auth() {
  local user tok dir=${LANKA_DOCKER_CONFIG:-/etc/lanka/docker}
  user=$(env_get LANKA_GHCR_USER); tok=$(env_get LANKA_GHCR_TOKEN)
  if [[ -z $user || -z $tok ]]; then
    echo "==> ghcr.io: no LANKA_GHCR_TOKEN in $ENV_FILE; pulling with the host's own docker login, or anonymously"
    return 0
  fi
  install -d -m 0700 "$dir"
  printf '%s' "$tok" | DOCKER_CONFIG=$dir docker login ghcr.io -u "$user" --password-stdin >/dev/null
  export DOCKER_CONFIG=$dir
  echo "==> ghcr.io: logged in as $user (private docker config $dir)"
}

compose() {
  local files=(-f "$LANKA_V2_DIR/docker-compose.yml")
  if [[ ${LANKA_PROD:-$(env_get LANKA_PROD)} == 1 ]]; then
    files+=(-f "$LANKA_V2_DIR/docker-compose.prod.yml")
  fi
  docker compose "${files[@]}" --env-file "$ENV_FILE" --profile green "$@"
}

# deployed_images: when this script is run directly (`compose.sh run --rm
# worker ...`) or a sourcing script calls it explicitly while the image
# variables are unset, use the images the running containers were deployed
# with. Without this, compose falls back to the `lanka*:dev` defaults and,
# finding no such image, BUILDS the engine on this shared host. deploy.sh and
# bootstrap.sh set the variables themselves; sourcing callers that do not must
# call `deployed_images` and verify the needed variable is non-empty.
deployed_images() {
  local svc var img
  for pair in serve:LANKA_IMAGE worker:LANKA_WORKER_IMAGE tools:LANKA_TOOLS_IMAGE; do
    svc=${pair%%:*}; var=${pair#*:}
    [[ -n ${!var:-} ]] && continue
    img=$(docker ps --filter "label=com.docker.compose.project=lanka-v2" \
      --filter "label=com.docker.compose.service=$svc" --format '{{.Image}}' 2>/dev/null | head -1)
    if [[ -z $img && $svc == serve ]]; then
      img=$(docker ps --filter "label=com.docker.compose.project=lanka-v2" \
        --filter "label=com.docker.compose.service=serve-green" --format '{{.Image}}' 2>/dev/null | head -1)
    fi
    if [[ -n $img ]]; then export "$var=$img"; fi
  done
  if [[ -z ${LANKA_WORKER_IMAGE:-} ]]; then
    echo "compose.sh: no running worker to take the image from; set LANKA_WORKER_IMAGE (and LANKA_IMAGE) to a pulled tag" >&2
  fi
}

if [[ ${BASH_SOURCE[0]} == "$0" ]]; then
  deployed_images
  compose "$@"
fi
