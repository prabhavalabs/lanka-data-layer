#!/usr/bin/env bash
# Turns a probe result into GitHub issue activity. Used by .github/workflows/monitor.yml.
#
#   incident.sh <probe.json> <previous-state.json|-> <new-state.json>
#
# Needs: gh (GH_TOKEN with issues: write), jq, GITHUB_REPOSITORY.
# State (kept between runs as a workflow artifact):
#   consecutive_failures, ok_streak, sig (failed check names), last_comment_epoch
#
# Rules:
#   - alert (open or update an issue) only after 2 consecutive failing probes;
#   - an open `incident` issue gets a comment when the set of failing checks changes,
#     and a reminder every 6 h; with the label `silenced` it gets neither;
#   - after 2 consecutive healthy probes the open issue gets a recovery comment and is closed.
set -euo pipefail

probe="$1"
prev="$2"
next="$3"
REPO="${GITHUB_REPOSITORY:?}"
RUN_URL="${GITHUB_SERVER_URL:-https://github.com}/$REPO/actions/runs/${GITHUB_RUN_ID:-0}"
REMIND_S=$((6 * 3600))
now="$(date +%s)"

pj() { if [ "$prev" != "-" ] && [ -s "$prev" ]; then jq -r "$1" "$prev"; else echo "${2:-0}"; fi; }
prev_fail="$(pj '.consecutive_failures // 0')"
prev_okstreak="$(pj '.ok_streak // 0')"
prev_sig="$(pj '.sig // ""' "")"
prev_comment="$(pj '.last_comment_epoch // 0')"

ok="$(jq -r '.ok' "$probe")"
sig="$(jq -r '[.checks[] | select(.ok | not) | .name] | join(",")' "$probe")"
summary="$(jq -r '.summary' "$probe")"
if [ "$ok" = true ]; then
  fail=0
  okstreak=$((prev_okstreak + 1))
else
  fail=$((prev_fail + 1))
  okstreak=0
fi
last_comment="$prev_comment"

open_json="$(gh issue list --repo "$REPO" --label incident --state open --limit 1 --json number,labels)"
open_num="$(jq -r '.[0].number // empty' <<<"$open_json")"
silenced="$(jq -r '[.[0].labels[]?.name] | index("silenced") != null' <<<"$open_json")"

ensure_labels() {
  gh label create incident --repo "$REPO" --color D73A4A --description "Production outage or degradation" 2>/dev/null || true
  gh label create silenced --repo "$REPO" --color BFD4F2 --description "Monitor stops commenting on this incident" 2>/dev/null || true
}

if [ "$ok" != true ] && [ "$fail" -ge 2 ]; then
  failing_lines="$(jq -r '.checks[] | select(.ok | not) | "- **" + .name + "**: " + .detail' "$probe")"
  if [ -z "$open_num" ]; then
    ensure_labels
    title="Incident: ${sig//,/, } failing ($(date -u +%F\ %H:%M) UTC)"
    body="$(
      cat <<EOF
The external monitor saw $fail consecutive failing probes of https://lanka-data-layer.prabhavalabs.com.

**What is failing**
$failing_lines

**All checks**
$summary

Probe run: $RUN_URL

The monitor probes every 10 minutes. It comments here when the set of failing checks changes (and every 6 hours while it lasts) and closes this issue after 2 healthy probes.

- Acknowledge or silence: add the label \`silenced\` (the monitor stops commenting, and still closes on recovery). Closing the issue by hand while the fault persists opens a new one on the next probe.
- Runbook: docs/architecture-v2/07-operations.md, section 10.
EOF
    )"
    gh issue create --repo "$REPO" --label incident --title "$title" --body "$body"
    last_comment="$now"
  elif [ "$silenced" != true ] && { [ "$sig" != "$prev_sig" ] || [ $((now - prev_comment)) -ge "$REMIND_S" ]; }; then
    if [ "$sig" != "$prev_sig" ]; then head="The set of failing checks changed."; else head="Still failing."; fi
    gh issue comment "$open_num" --repo "$REPO" --body "$(
      cat <<EOF
$head ($fail consecutive failing probes)

$failing_lines

**All checks**
$summary

Probe run: $RUN_URL
EOF
    )"
    last_comment="$now"
  fi
elif [ "$ok" = true ] && [ "$okstreak" -ge 2 ] && [ -n "$open_num" ]; then
  gh issue close "$open_num" --repo "$REPO" --comment "$(
    cat <<EOF
Recovered: $okstreak consecutive healthy probes.

$summary

Probe run: $RUN_URL
EOF
  )"
  last_comment="$now"
fi

jq -n --argjson f "$fail" --argjson o "$okstreak" --arg sig "$sig" --argjson lc "$last_comment" --argjson now "$now" \
  '{consecutive_failures:$f, ok_streak:$o, sig:$sig, last_comment_epoch:$lc, at:$now}' >"$next"
cat "$next"
