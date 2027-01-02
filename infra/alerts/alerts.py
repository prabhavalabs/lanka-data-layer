#!/usr/bin/env python3
"""Sends a Telegram message when Lanka Data Layer needs attention, and one more when it is fixed.

Run every 5 minutes by lanka-alerts.timer. It reads the public pages and the status API
(docs/architecture-v2/07-operations.md, section 10), so it sees what a visitor sees and holds no
database password, and once an hour the Treasury's list of gazettes. What it knows between runs is one JSON file in the state directory.

    alerts.py            one check (what the timer runs)
    alerts.py --dry-run  print what would be sent; send and remember nothing
    alerts.py --test     send a test message

Settings (JSON, root only): {"token": "...", "chat_id": 123}, from $CREDENTIALS_DIRECTORY/telegram
or $LANKA_TELEGRAM_FILE. Standard library only.
"""

import json
import os
import re
import sys
import time
import urllib.error
import urllib.request
from datetime import datetime, timedelta, timezone
from html import unescape

BASE = os.environ.get("LANKA_ALERTS_BASE", "https://lanka-data-layer.prabhavalabs.com").rstrip("/")
COLOMBO = timezone(timedelta(hours=5, minutes=30))
HOUR = 3600
MAX_TEXT = 3900  # Telegram cuts at 4096
# the vehicle tax page: its rates are kept by hand, with the day they were last compared with the orders
TAX_MODEL = os.path.join(os.path.dirname(os.path.abspath(__file__)), "../../web-v2/src/features/vehicle-tax/model.ts")
TREASURY = "https://www.treasury.gov.lk/acts-gazettes-circulars"
TAX_ORDER = re.compile(
    r"excise \(? ?special|luxury tax|motor vehicle|customs ordinance|revenue protection|social security contribution|value added tax"
    r"|නිෂ්පාදන බදු|මෝටර්|රේගු ආඥා|සුඛෝපභෝගී|ආදායම් ආරක්ෂ|සමාජ ආරක්ෂණ|එකතු කළ අගය",
    re.I,
)


class Unreachable(Exception):
    """A page or an API answer that did not come."""


def get(path):
    """A page of our site, or of another when `path` is a whole address."""
    req = urllib.request.Request(path if path.startswith("https://") else BASE + path, headers={"User-Agent": "lanka-alerts/1"})
    try:
        with urllib.request.urlopen(req, timeout=20) as r:
            return r.read()
    except urllib.error.HTTPError as e:
        raise Unreachable(f"{path} answers HTTP {e.code}") from None
    except (OSError, ValueError) as e:
        raise Unreachable(f"{path} does not answer ({type(e).__name__})") from None


def api(path, get=get):
    try:
        return json.loads(get(path))["data"]
    except (ValueError, KeyError, TypeError):
        raise Unreachable(f"{path} gives no proper answer") from None


def day(stamp):
    """An API time as a date in Sri Lanka: "1 January 2027"."""
    if not stamp:
        return None
    t = datetime.fromisoformat(stamp.replace("Z", "+00:00")).astimezone(COLOMBO)
    return f"{t.day} {t:%B %Y}"


def first_line(text, limit=180):
    """The first line of an error, or the first point of its list, without file names of the store."""
    lines = [" ".join(x.split()).removeprefix("- ") for x in (text or "").strip().split("\n")]
    line = lines[1] if len(lines) > 1 and lines[0].endswith(":") else lines[0]
    line = re.sub(r"/store/\S*?(?=:|\s|$)", "the file", line)
    parts = line.split(": ")
    line = ": ".join(x for k, x in enumerate(parts) if x not in parts[:k])
    return line if len(line) <= limit else line[: limit - 1] + "…"


def title(get, name):
    """The title of a dataset with its id, or the id alone when the title cannot be read."""
    try:
        t = api(f"/v2/datasets/{name}", get).get("title")
    except (Unreachable, AttributeError):
        t = None
    return f"{t} ({name})" if t else name


def problem(group, text, wait=0, remind=24):
    """`group`: the check it comes from. `wait`: hours it must last first. `remind`: hours between reminders."""
    return {"group": group, "text": text, "wait": wait, "remind": remind}


# ── what can be wrong ────────────────────────────────────────────────────────


def check_site(get):
    for path in ("/", "/v2/health"):
        body = get(path)
        if path == "/" and b'<div id="root"' not in body:
            raise Unreachable("the home page is not the app")
    return {}


def check_status(get, now):
    s = api("/v2/status", get)
    out = {}
    if s.get("overall") != "ok":
        why = "; ".join(r["text"] if isinstance(r, dict) else str(r) for r in s.get("reasons", []))
        out["status"] = problem("status", f"The server reports that it is {s.get('overall')}: {first_line(why) or 'no reason given'}.", wait=0.1, remind=12)
    release = s.get("release") or {}
    train = release.get("last_train") or {}
    if train.get("outcome") == "failed":
        out["release"] = problem("status", "The last data release failed. New figures are not public until one succeeds.", remind=12)
    elif train.get("at"):
        age = (now - datetime.fromisoformat(train["at"].replace("Z", "+00:00")).timestamp()) / HOUR
        if age > 27:
            out["release"] = problem("status", f"The daily data release has not run for {age:.0f} hours. New figures are not public.", remind=12)
    return out


def check_review(get, _now):
    out = {}
    for d in api("/v2/status/datasets", get):
        if not d.get("review_open"):
            continue
        name = d["dataset_id"]
        label = title(get, name)
        if d.get("published_at"):
            text = f"{label}: an update is waiting for your review. The public figures stay as they were on {day(d['published_at'])} until then."
            # a reviewer at work needs a moment
            out[f"review:{name}"] = problem("review", text, wait=1, remind=24)
        else:
            out[f"review:{name}"] = problem("review", f"{label}: a new dataset is waiting for your review. It is not public yet.", wait=1, remind=168)
    return out


def check_sources(get, _now):
    errors = {}
    others = {}
    for i in api("/v2/status/incidents?open=1", get):
        detail = i.get("detail") or {}
        if i["kind"] == "source_failing":
            errors[i["subject"]] = detail.get("last_error")
        elif i["kind"] in ("expected_missing", "url_pattern_broken", "template_miss"):
            continue  # upstream is late or moved: the source turns "failing" when it matters
        elif i["kind"] == "job_failed" and i["subject"].startswith("ingest:"):
            continue  # the same failure as its source
        elif i["kind"] == "backup_stale":
            what = "database" if i["subject"] == "pg" else "files"
            last = day(detail.get("last_ok_at"))
            text = f"The daily backup of the {what} is late. " + (f"The last good one is from {last}." if last else "There is no good one yet.")
            others[f"incident:backup_stale:{i['subject']}"] = problem("sources", text, wait=0.5, remind=24)
        else:
            what = i["kind"].replace("_", " ")
            others[f"incident:{i['kind']}:{i['subject']}"] = problem("sources", f"{what}: {i['subject']}. {first_line(detail.get('error'))}".strip(), wait=0.5, remind=72)
    out = dict(others)
    for s in api("/v2/status/sources", get):
        if s["state"] != "failing":
            continue
        name = s["source_id"]
        since = day(s.get("last_success_at"))
        text = f"{name}: reading this source failed {s.get('consecutive_failures')} times in a row."
        text += f" Its figures were last checked on {since}." if since else ""
        why = first_line(errors.get(name))
        out[f"source:{name}"] = problem("sources", text + (f" Reason: {why}" if why else ""), remind=72)
    return out


def tax_checked():
    """The day the rates of the vehicle tax page were last compared with the orders (YYYY-MM-DD)."""
    with open(TAX_MODEL, encoding="utf-8") as f:
        return re.search(r"CHECKED = '(\d{4}-\d\d-\d\d)'", f.read()).group(1)


def check_tax(get, _now):
    """Orders that may change the vehicle tax, newer than that day. They stay open until the page is brought up to date."""
    since = tax_checked()
    page = get(TREASURY).decode("utf-8", "replace")
    orders = {}
    listed = 0
    for row in re.findall(r"(?s)<tr\b.*?</tr>", page):
        cells = [" ".join(unescape(re.sub(r"<[^>]+>", " ", c)).split()) for c in re.findall(r"(?s)<td\b.*?</td>", row)]
        if len(cells) < 4 or not re.fullmatch(r"\d\d-\d\d-\d{4}", cells[0]):
            continue
        listed += 1
        orders[cells[1]] = ("-".join(reversed(cells[0].split("-"))), cells[3])
    if not listed:
        raise Unreachable("the Treasury's list of gazettes has no rows")
    for g in api(f"/v2/gazettes?from={since}&kind=regulations,other&limit=50", get):
        orders.setdefault(g["number"], (g["issued_on"], (g.get("title") or {}).get("en") or ""))
    out = {}
    for number, (issued, name) in orders.items():
        if issued > since and TAX_ORDER.search(name):
            out[f"tax:{number}"] = problem("tax", f"Gazette {number} of {issued} may change vehicle taxes: {first_line(name)}. The vehicle tax page shows the older rates until it is checked.", remind=72)
    return out


def look(get=get, now=None):
    """Everything wrong right now, and the groups of checks that could be read."""
    now = time.time() if now is None else now
    try:
        check_site(get)
    except Unreachable as e:
        # with the site down nothing else can be known
        return {"site": problem("site", f"The website is not working: {e}.", wait=0.07, remind=6)}, {"site"}
    found, read = {}, {"site"}
    for group, check in (("status", check_status), ("review", check_review), ("sources", check_sources)):
        try:
            found.update(check(get, now))
            read.add(group)
        except Unreachable as e:
            found[f"unread:{group}"] = problem("site", f"The status page cannot be read: {e}.", wait=0.5, remind=12)
    if now % HOUR < 5 * 60:  # another organisation's site: once an hour is enough
        try:
            found.update(check_tax(get, now))
            read.add("tax")
        except (Unreachable, OSError, AttributeError) as e:
            found["unread:tax"] = problem("tax", f"New tax orders cannot be looked up: {e}.", wait=48, remind=168)
    return found, read


# ── what to say ──────────────────────────────────────────────────────────────


def decide(found, read, state, now):
    """(new, reminders, fixed, next state). A problem is told once it has lasted `wait` hours."""
    new, again, fixed, after = [], [], [], {}
    for key, p in found.items():
        was = state.get(key, {})
        rec = {"group": p["group"], "text": p["text"], "since": was.get("since", now), "told": was.get("told")}
        if rec["told"] is None:
            if now - rec["since"] >= p["wait"] * HOUR:
                new.append(p["text"])
                rec["told"] = now
        elif now - rec["told"] >= p["remind"] * HOUR:
            again.append(p["text"])
            rec["told"] = now
        after[key] = rec
    for key, was in state.items():
        if key in found:
            continue
        if was["group"] not in read:
            after[key] = was  # not looked at this time: neither fixed nor worse
        elif was.get("told") is not None:
            fixed.append(was["text"])
    return new, again, fixed, after


def message(new, again, fixed):
    parts = []
    for title, rows in (("🔴 Needs attention", new), ("🟠 Still open", again), ("🟢 Fixed", fixed)):
        if rows:
            parts.append(title + "\n" + "\n".join(f"• {r}" for r in rows))
    if not parts:
        return None
    text = "Lanka Data Layer\n\n" + "\n\n".join(parts)
    if len(text) > MAX_TEXT:
        text = text[:MAX_TEXT].rsplit("\n", 1)[0] + "\n… and more"
    return f"{text}\n\n{BASE}/status"


def settings():
    folder = os.environ.get("CREDENTIALS_DIRECTORY")
    path = os.path.join(folder, "telegram") if folder else os.environ.get("LANKA_TELEGRAM_FILE", "/etc/lanka/telegram.json")
    with open(path, encoding="utf-8") as f:
        return json.load(f)


def telegram(conf, method, **body):
    """Calls the bot. The token is part of the address, so no error may carry the address."""
    req = urllib.request.Request(f"https://api.telegram.org/bot{conf['token']}/{method}", json.dumps(body).encode(), {"Content-Type": "application/json"})
    try:
        with urllib.request.urlopen(req, timeout=20) as r:
            return json.load(r)["result"]
    except urllib.error.HTTPError as e:
        try:
            why = json.load(e).get("description", "")
        except ValueError:
            why = ""
        raise SystemExit(f"Telegram answers HTTP {e.code} {why}") from None
    except (OSError, ValueError, KeyError) as e:
        raise SystemExit(f"Telegram does not answer ({type(e).__name__})") from None


def send(conf, text):
    telegram(conf, "sendMessage", chat_id=conf["chat_id"], text=text, link_preview_options={"is_disabled": True})


def main(args):
    if args == ["--test"]:
        send(settings(), "Lanka Data Layer\n\nThis is a test. Alerts will reach you here.")
        return print("sent")
    dry = args == ["--dry-run"]
    if args and not dry:
        raise SystemExit(__doc__)
    path = os.path.join(os.environ.get("STATE_DIRECTORY", "."), "state.json")
    try:
        with open(path, encoding="utf-8") as f:
            state = json.load(f)
    except FileNotFoundError:
        state = {}
    except ValueError:
        print("the state file was damaged: starting again")
        state = {}
    now = time.time()
    found, read = look(now=now)
    new, again, fixed, after = decide(found, read, state, now)
    text = message(new, again, fixed)
    print(f"{len(found)} open, {len(new)} new, {len(again)} reminders, {len(fixed)} fixed; read: {' '.join(sorted(read))}")
    if dry:
        return print(text or "nothing to send", *(f"  waiting: {p['text']}" for k, p in found.items() if after[k]["told"] is None), sep="\n")
    if text:
        send(settings(), text)  # when this fails the state stays as it was, and the next run tries again
    with open(path + ".new", "w", encoding="utf-8") as f:
        json.dump(after, f)
    os.replace(path + ".new", path)


if __name__ == "__main__":
    main(sys.argv[1:])
