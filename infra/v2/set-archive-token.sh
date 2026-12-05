#!/usr/bin/env bash
# infra/v2/set-archive-token.sh: turn the documents archive job on (or off).
# Run as root on the VPS. The token (write access to the archive repository,
# lanka-data-layer/archive-gazettes) is read from stdin or a hidden prompt,
# never from an argument, and never printed:
#
#   infra/v2/set-archive-token.sh            # prompts (input hidden)
#   infra/v2/set-archive-token.sh --clear    # GitHub mirror off again (harvest keeps running)
#
# It rewrites LANKA_ARCHIVE_GITHUB_TOKEN in /etc/lanka/v2.env (0600 kept) and
# recreates the worker so the daily maintenance job picks it up.
set -euo pipefail

HERE=$(cd "$(dirname "$0")" && pwd)
ENV_FILE=${ENV_FILE:-/etc/lanka/v2.env}
[[ $EUID -eq 0 ]] || { echo "run as root" >&2; exit 1; }
[[ -f $ENV_FILE ]] || { echo "$ENV_FILE not found: run bootstrap.sh first" >&2; exit 1; }

if [[ ${1:-} == --clear ]]; then
  token=""
elif [[ -t 0 ]]; then
  read -rsp "archive token (input hidden): " token
  echo
else
  read -r token
fi
[[ ${1:-} == --clear || -n $token ]] || { echo "empty token" >&2; exit 1; }

umask 077
tmp=$(mktemp "$ENV_FILE.XXXXXX")
{
  grep -v '^LANKA_ARCHIVE_GITHUB_TOKEN=' "$ENV_FILE" || true
  printf 'LANKA_ARCHIVE_GITHUB_TOKEN=%s\n' "$token"
} >"$tmp"
chmod 0600 "$tmp"
chown root:root "$tmp"
mv "$tmp" "$ENV_FILE"
unset token

# shellcheck source=compose.sh
source "$HERE/compose.sh"
compose up -d --no-deps --force-recreate worker >/dev/null
if [[ ${1:-} == --clear ]]; then echo "archive token cleared; worker recreated"; else echo "archive token set; worker recreated"; fi
