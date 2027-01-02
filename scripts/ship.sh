#!/usr/bin/env bash
# Test here, build here, deploy: no CI in between.
#
#   scripts/ship.sh                    # deploy main
#   scripts/ship.sh --rollback <sha>   # back to a commit shipped earlier (the server keeps the last 3)
#
# 1. the checkout is clean and is origin/main;
# 2. scripts/check.sh passes (skipped when exactly this tree already passed),
#    while the Linux binaries build; the binaries are left out when nothing
#    under engine/ changed since the deployed commit;
# 3. the web bundles and the binaries are uploaded, and infra/deploy.sh does
#    the usual migrate, blue/green switch and health check on the server;
# 4. the public site answers with the new commit.
#
# Nothing on the server changes until every check has passed. HOST defaults
# to the `vps` ssh alias (Tailscale).
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)
cd "$ROOT"
HOST=${LANKA_HOST:-vps}
SITE=${LANKA_SITE:-https://lanka-data-layer.prabhavalabs.com}
REMOTE_REPO=/opt/lanka-data-layer
STAGE=/srv/lanka/ship
LOGS=$ROOT/engine/target
say() { printf '==> %s\n' "$*"; }
die() { printf 'ship: %s\n' "$*" >&2; exit 1; }
remote() { ssh -o BatchMode=yes -o ServerAliveInterval=30 "$HOST" "$@"; }

# deploy SHA: run the commit's own deploy.sh on the server, one at a time
deploy() {
  local sha=$1
  remote "set -e; cd $REMOTE_REPO; git fetch -q origin; git show $sha:infra/deploy.sh >$STAGE/$sha/deploy.sh; touch $STAGE/$sha
    LANKA_SHIP=$STAGE/$sha flock -n $STAGE/lock bash $STAGE/$sha/deploy.sh $sha
    ls -1dt $STAGE/*/ | tail -n +4 | xargs -r rm -rf --" || die "the deploy failed (see above); the site keeps serving the previous version unless the switch had already happened"
  say "check the public site"
  curl -fsS --retry 5 --retry-delay 2 "$SITE/v1/health" >/dev/null
  curl -fsS "$SITE/" | grep -q '<div id="root">' || die "the home page is not the app"
  local rev
  rev=$(curl -fsS "$SITE/v2/health")
  grep -q "\"git_rev\":\"$sha\"" <<<"$rev" || die "the site does not report $sha: $rev"
  say "live: $sha in ${SECONDS}s"
}

if [[ ${1:-} == --rollback ]]; then
  sha=$(git rev-parse --short=12 "${2:?usage: scripts/ship.sh --rollback <sha>}^{commit}")
  remote "test -d $STAGE/$sha" || die "$sha is not among the last commits shipped: $(remote "ls -1t $STAGE" | tr '\n' ' ')"
  deploy "$sha"; exit 0
fi
[[ $# == 0 ]] || { sed -n '2,6p' "$0"; exit 2; }

git fetch -q origin
[[ -z $(git status --porcelain) ]] || die "uncommitted changes"
[[ $(git rev-parse HEAD) == "$(git rev-parse origin/main)" ]] || die "this checkout is not origin/main (git checkout main && git pull)"
sha=$(git rev-parse --short=12 HEAD)
live=$(remote "docker ps --filter label=com.docker.compose.project=lanka-v2 --filter label=com.docker.compose.service=worker --format '{{.Image}}'" | sed 's/.*://')
say "ship $sha (live: ${live:-none})"

# The runtime images come from GitHub's full build; say so before testing.
want=$(cat infra/v2/Dockerfile infra/v2/tools.Dockerfile | shasum -a 256 | cut -c1-16)
[[ $(remote 'cat /etc/lanka/image-base 2>/dev/null' || true) == "$want" ]] ||
  die "infra/v2/Dockerfile or tools.Dockerfile changed since the last full image build. Run the Deploy workflow once: gh workflow run deploy.yml"

build_pid=
if [[ -n $live ]] && git cat-file -e "$live^{commit}" 2>/dev/null && git diff --quiet "$live" HEAD -- engine; then
  say "engine unchanged since $live: its images are reused"
else
  scripts/build-linux.sh >"$LOGS/build-linux.log" 2>&1 &
  build_pid=$!
fi
mark=$(git rev-parse --git-dir)/lanka-checked
if [[ $(cat "$mark" 2>/dev/null) == "$(git write-tree)" && -f web/dist/index.html && -f web-v2/dist/index.html &&
  -z $(find web/dist web-v2/dist -newer "$mark" -type f | head -1) ]]; then
  say "this tree already passed every check"
else
  scripts/check.sh || { [[ -z $build_pid ]] || pkill -P "$build_pid" 2>/dev/null || true; die "checks failed: nothing was deployed"; }
  [[ -z $(git status --porcelain) ]] || die "the build changed tracked files; commit them first: $(git status --porcelain | head -3)"
fi
if [[ -n $build_pid ]]; then
  wait "$build_pid" || { tail -30 "$LOGS/build-linux.log"; die "the Linux build failed: nothing was deployed"; }
fi

say "upload"
remote "mkdir -p $STAGE/$sha/bin"
rsync -az --delete web/dist/ "$HOST:$STAGE/$sha/web/" &
rsync -az --delete web-v2/dist/ "$HOST:$STAGE/$sha/web-v2/" &
if [[ -n $build_pid ]]; then
  B=engine/target/x86_64-unknown-linux-gnu/release
  rsync -az "$B/lanka" "$B/lanka-extractd" "$HOST:$STAGE/$sha/bin/" &
else
  remote "for n in lanka lanka-worker lanka-tools; do
      i=\$(docker images -q ghcr.io/prabhavalabs/\$n:$live | head -1); [ -n \"\$i\" ] || i=\$(docker images -q \$n:$live | head -1)
      [ -n \"\$i\" ] || { echo \"the server has no image \$n:$live to reuse\" >&2; exit 1; }
      docker tag \"\$i\" \$n:$sha || exit 1; done" &
fi
for j in $(jobs -p); do wait "$j" || die "upload failed: nothing was deployed"; done

say "deploy"
deploy "$sha"
