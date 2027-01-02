#!/usr/bin/env bash
# infra/alerts/install.sh: Telegram alerts on (or off). Run as root on the VPS.
#
#   infra/alerts/install.sh <code>    # first time: the bot token on stdin, never as an argument
#   infra/alerts/install.sh           # again, after the unit files changed
#   infra/alerts/install.sh --off     # stop, and forget the token and what was told
#
# <code> is any word you choose. Before running this, open https://t.me/<bot>?start=<code> and
# press Start: the alerts go to the private chat that sent exactly that code, to nobody else.
# The token and the chat are kept in /etc/lanka/telegram.json (root only, 0600).
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
CONF=/etc/lanka/telegram.json
UNITS=/etc/systemd/system
[[ $EUID -eq 0 ]] || { echo "run as root" >&2; exit 1; }

if [[ ${1:-} == --off ]]; then
  systemctl disable --now lanka-alerts.timer 2>/dev/null || true
  rm -f "$UNITS/lanka-alerts.service" "$UNITS/lanka-alerts.timer" "$CONF"
  rm -rf /var/lib/private/lanka-alerts /var/lib/lanka-alerts
  systemctl daemon-reload
  echo "alerts are off"; exit 0
fi

if [[ -n ${1:-} ]]; then
  umask 077
  tmp=$(mktemp "$CONF.XXXXXX")
  trap 'rm -f "$tmp"' EXIT
  python3 -I -c '
import json, sys
sys.dont_write_bytecode = True
sys.path.insert(0, sys.argv[1])
import alerts
conf = {"token": sys.stdin.readline().strip()}
if not conf["token"]:
    raise SystemExit("no token on stdin")
chats = {
    u["message"]["chat"]["id"]
    for u in alerts.telegram(conf, "getUpdates")
    if u.get("message", {}).get("text") == f"/start {sys.argv[2]}" and u["message"]["chat"]["type"] == "private"
}
if len(chats) != 1:
    raise SystemExit(f"{len(chats)} private chats sent the code: open the link of the bot with the code and press Start")
conf["chat_id"] = chats.pop()
json.dump(conf, sys.stdout)
' "$HERE" "$1" >"$tmp"
  mv "$tmp" "$CONF"
  trap - EXIT
fi
[[ -s $CONF ]] || { echo "no token yet: give a code and the token on stdin (see the top of this file)" >&2; exit 1; }

install -m 0644 "$HERE/lanka-alerts.service" "$HERE/lanka-alerts.timer" "$UNITS/"
systemctl daemon-reload
if [[ -n ${1:-} ]]; then LANKA_TELEGRAM_FILE=$CONF python3 -I "$HERE/alerts.py" --test; fi
systemctl enable --now lanka-alerts.timer
systemctl start lanka-alerts.service
journalctl -u lanka-alerts.service -n 3 --no-pager -o cat
