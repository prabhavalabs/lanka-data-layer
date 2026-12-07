#!/usr/bin/env bash
# infra/v2/set-archive-token.sh: turn the documents archive job on (or off).
# Run as root on the VPS. The token must be a fine-grained personal access
# token whose resource owner is the `lanka-data-layer` organisation, for the
# repositories `archive-gazettes` and `archive-sources` (and `archive-private`
# later, plus one per collection in LANKA_ARCHIVE_EXTRA), with Contents
# read/write and Workflows read/write. It is read from stdin or a hidden
# prompt, never from an argument, and never printed:
#
#   infra/v2/set-archive-token.sh            # prompts (input hidden)
#   infra/v2/set-archive-token.sh --clear    # GitHub mirror off again (harvest keeps running)
#
# It rewrites LANKA_ARCHIVE_GITHUB_TOKEN in /etc/lanka/v2.env (0600 kept) and
# recreates the worker from its deployed image (--no-build) so the daily
# maintenance job picks it up.
set -euo pipefail

HERE=$(cd "$(dirname "$0")" && pwd)
ENV_FILE=${ENV_FILE:-/etc/lanka/v2.env}
[[ $EUID -eq 0 ]] || { echo "run as root" >&2; exit 1; }
[[ -f $ENV_FILE ]] || { echo "$ENV_FILE not found: run bootstrap.sh first" >&2; exit 1; }

# shellcheck source=compose.sh
source "$HERE/compose.sh"
deployed_images
[[ -n ${LANKA_WORKER_IMAGE:-} ]] || { echo "no running worker to take the image from; run a deploy first" >&2; exit 1; }

if [[ ${1:-} == --clear ]]; then
  token=""
elif [[ -t 0 ]]; then
  read -rsp "Fine-grained personal access token whose resource owner is the lanka-data-layer organisation, for archive-gazettes and archive-sources (and archive-private later, plus one per collection in LANKA_ARCHIVE_EXTRA), with Contents read/write and Workflows read/write.
archive token (input hidden): " token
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

compose up -d --no-deps --no-build --force-recreate worker >/dev/null
if [[ ${1:-} == --clear ]]; then echo "archive token cleared; worker recreated"; else echo "archive token set; worker recreated"; fi
