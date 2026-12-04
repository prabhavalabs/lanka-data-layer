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
# deploy.sh and bootstrap.sh source this file for `compose`; they do not
# run it as a command.
set -euo pipefail

LANKA_V2_DIR=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
ENV_FILE=${ENV_FILE:-/etc/lanka/v2.env}
[[ -f $ENV_FILE ]] || ENV_FILE=$LANKA_V2_DIR/.env

# env_get NAME: the last NAME=value line of the env file (empty when absent).
env_get() { { grep -E "^$1=" "$ENV_FILE" 2>/dev/null || true; } | tail -1 | cut -d= -f2-; }

compose() {
  local files=(-f "$LANKA_V2_DIR/docker-compose.yml")
  if [[ ${LANKA_PROD:-$(env_get LANKA_PROD)} == 1 ]]; then
    files+=(-f "$LANKA_V2_DIR/docker-compose.prod.yml")
  fi
  docker compose "${files[@]}" --env-file "$ENV_FILE" --profile green "$@"
}

if [[ ${BASH_SOURCE[0]} == "$0" ]]; then
  compose "$@"
fi
