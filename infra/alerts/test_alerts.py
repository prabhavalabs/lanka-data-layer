"""The alert rules without a network: python3 -I infra/alerts/test_alerts.py"""

import json
import sys
import unittest
from pathlib import Path

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).parent))
import alerts  # noqa: E402

NOW = 1_798_850_000.0  # 1 January 2027
CHECKED = alerts.tax_checked
HOME = b'<html><div id="root"></div></html>'


def treasury(*rows):
    cells = lambda r: "".join(f'<td class="x">{c}</td>' for c in (*r, '<a href="/f">Download</a>'))
    return ("<table><tr><th>Date</th></tr>" + "".join(f"<tr>{cells(r)}</tr>" for r in rows) + "</table>").encode()


def site(**change):
    """A healthy site; `change` replaces the answer of one path (an exception is raised)."""
    pages = {
        "home": HOME,
        "health": {},
        "status": {"overall": "ok", "reasons": [], "release": {"last_train": {"outcome": "released", "at": "2027-01-01T20:30:00Z"}}},
        "datasets": [{"dataset_id": "gdp", "review_open": False, "published_at": "2026-12-20T10:00:00Z"}],
        "sources": [{"source_id": "cbsl", "state": "fresh"}, {"source_id": "old", "state": "paused", "consecutive_failures": 4}],
        "incidents": [],
        "gazettes": [],
        "treasury": treasury(("31-12-2026", "2521/43", "Fiscal Policy Department", "under Section 3 of the Excise (Special Provisions) Act, No. 13 of 1989")),
        **change,
    }
    names = {"/": "home", "/v2/health": "health", "/v2/status": "status", "/v2/status/datasets": "datasets", "/v2/status/sources": "sources", "/v2/status/incidents?open=1": "incidents", alerts.TREASURY: "treasury"}

    def get(path):
        if path == "/v2/datasets/irrigation-river-water-levels":
            return b'{"data": {"title": "River water levels"}}'
        if path.startswith("/v2/gazettes?"):
            return json.dumps({"data": pages["gazettes"]}).encode()
        if path not in names:
            raise alerts.Unreachable(f"{path} answers HTTP 404")
        v = pages[names[path]]
        if isinstance(v, Exception):
            raise v
        return v if isinstance(v, bytes) else json.dumps({"data": v}).encode()

    return get


class Alerts(unittest.TestCase):
    def run_at(self, get, state, hours=0.0):
        now = NOW + hours * 3600
        found, read = alerts.look(get, NOW)
        return alerts.decide(found, read, state, now)

    def test_nothing_wrong_says_nothing(self):
        new, again, fixed, state = self.run_at(site(), {})
        self.assertEqual((new, again, fixed, state), ([], [], [], {}))
        self.assertIsNone(alerts.message(new, again, fixed))

    def test_a_stuck_update_is_told_after_an_hour_once_a_day_and_when_fixed(self):
        stuck = site(datasets=[{"dataset_id": "irrigation-river-water-levels", "review_open": True, "published_at": "2026-11-22T20:00:00Z"}])
        new, _, _, state = self.run_at(stuck, {})
        self.assertEqual(new, [])
        new, _, _, state = self.run_at(stuck, state, 1)
        self.assertEqual(len(new), 1)
        self.assertTrue(new[0].startswith("River water levels (irrigation-river-water-levels): an update is waiting"))
        self.assertIn("as they were on 23 November 2026", new[0])  # the day in Sri Lanka
        new, again, _, state = self.run_at(stuck, state, 2)
        self.assertEqual((new, again), ([], []))
        _, again, _, state = self.run_at(stuck, state, 25)
        self.assertEqual(len(again), 1)
        _, _, fixed, state = self.run_at(site(), state, 26)
        self.assertEqual(len(fixed), 1)
        self.assertEqual(state, {})

    def test_a_review_that_is_done_within_the_hour_is_never_mentioned(self):
        stuck = site(datasets=[{"dataset_id": "gdp", "review_open": True, "published_at": "2026-11-22T20:00:00Z"}])
        *_, state = self.run_at(stuck, {})
        new, again, fixed, state = self.run_at(site(), state, 0.5)
        self.assertEqual((new, again, fixed, state), ([], [], [], {}))

    def test_a_dataset_that_was_never_public_is_repeated_weekly(self):
        waiting = site(datasets=[{"dataset_id": "noise", "review_open": True, "published_at": None}])
        *_, state = self.run_at(waiting, {})
        new, _, _, state = self.run_at(waiting, state, 1)
        self.assertIn("not public yet", new[0])
        self.assertEqual(self.run_at(waiting, state, 100)[1], [])
        self.assertEqual(len(self.run_at(waiting, state, 170)[1]), 1)

    def test_a_failing_source_gives_its_reason_once_and_not_its_job(self):
        broken = site(
            sources=[{"source_id": "faostat", "state": "failing", "consecutive_failures": 4, "last_success_at": "2026-12-25T13:55:16Z"}],
            incidents=[
                {"kind": "source_failing", "subject": "faostat", "detail": {"last_error": 'code "600" is not in the list\n  - more\n  - lines'}},
                {"kind": "job_failed", "subject": "ingest:faostat", "detail": {"error": "the same"}},
            ],
        )
        new, *_ = self.run_at(broken, {})
        self.assertEqual(len(new), 1)
        self.assertIn('failed 4 times in a row. Its figures were last checked on 25 December 2026. Reason: code "600" is not in the list', new[0])
        self.assertNotIn("more", new[0])

    def test_a_late_backup_is_told_in_plain_words(self):
        late = site(incidents=[{"kind": "backup_stale", "subject": "pg", "detail": {"last_ok_at": "2026-12-30T01:40:00Z"}}])
        *_, state = self.run_at(late, {})
        new, *_ = self.run_at(late, state, 1)
        self.assertEqual(new, ["The daily backup of the database is late. The last good one is from 30 December 2026."])

    def test_a_new_tax_order_is_told_until_the_page_is_checked_again(self):
        on_the_hour = NOW - NOW % 3600
        alerts.tax_checked = lambda: "2027-01-02"
        old = ("31-12-2026", "2521/43", "Fiscal", "under Section 3 of the Excise (Special Provisions) Act, No. 13 of 1989")
        new = ("09-02-2027", "2527/10 ", "Fiscal", "under Section 3 of the Excise (Special Provisions) Act, No. 13 of 1989")
        other = ("10-02-2027", "2527/12", "Fiscal", "Order under the Ports and Airports Development Levy Act, No. 18 of 2011")
        archived = [{"number": "2527/11", "issued_on": "2027-02-09", "title": {"en": "Notification under the Finance Act, Luxury Tax on Motor Vehicles"}}]
        get = site(treasury=treasury(other, new, old), gazettes=archived)
        found, read = alerts.look(get, on_the_hour)
        self.assertEqual(sorted(found), ["tax:2527/10", "tax:2527/11"])
        told, *_, state = alerts.decide(found, read, {}, on_the_hour)
        self.assertEqual(len(told), 2)
        # between the hours nobody looks, and nothing is called fixed
        found, read = alerts.look(get, on_the_hour + 1800)
        self.assertEqual((found, "tax" in read), ({}, False))
        self.assertEqual(alerts.decide(found, read, state, on_the_hour + 1800)[2], [])
        alerts.tax_checked = lambda: "2027-02-10"
        found, read = alerts.look(get, on_the_hour + 3600)
        self.assertEqual(len(alerts.decide(found, read, state, on_the_hour + 3600)[2]), 2)

    def test_an_empty_treasury_list_is_told_after_two_days(self):
        on_the_hour = NOW - NOW % 3600
        get = site(treasury=b"<h1>Moved</h1>")
        found, read = alerts.look(get, on_the_hour)
        self.assertNotIn("tax", read)
        told, *_, state = alerts.decide(found, read, {}, on_the_hour)
        self.assertEqual(told, [])
        self.assertEqual(len(alerts.decide(found, read, state, on_the_hour + 48 * 3600)[0]), 1)

    def test_the_day_of_the_last_check_is_read_from_the_page_itself(self):
        self.assertRegex(CHECKED(), r"^20\d\d-\d\d-\d\d$")

    def test_reasons_are_short_and_plain(self):
        self.assertEqual(alerts.first_line('publishing x: validation failed for x:\n  - code "600" is not in the list\n  - more'), 'code "600" is not in the list')
        self.assertEqual(alerts.first_line("/store/raw/94/a1/94a1b5: not a TIFF: no signature: no signature"), "the file: not a TIFF: no signature")
        self.assertEqual(alerts.first_line(None), "")
        self.assertEqual(len(alerts.first_line("x" * 500)), 180)

    def test_one_failed_look_at_the_site_is_no_alert_and_hides_no_other_problem(self):
        waiting = site(datasets=[{"dataset_id": "noise", "review_open": True, "published_at": None}])
        *_, state = self.run_at(waiting, {})
        *_, state = self.run_at(waiting, state, 1)
        down = site(health=alerts.Unreachable("/v2/health answers HTTP 502"))
        new, _, fixed, state = self.run_at(down, state, 1.1)
        self.assertEqual((new, fixed), ([], []), "the dataset is not fixed because the site is down")
        new, _, fixed, state = self.run_at(down, state, 1.2)
        self.assertEqual((len(new), fixed), (1, []))
        self.assertIn("HTTP 502", new[0])
        new, _, fixed, state = self.run_at(waiting, state, 1.3)
        self.assertEqual((new, len(fixed)), ([], 1))
        self.assertIn("review:noise", state)

    def test_a_site_that_serves_something_else_is_down(self):
        found, read = alerts.look(site(home=b"<h1>Welcome to nginx</h1>"), NOW)
        self.assertEqual((list(found), read), (["site"], {"site"}))

    def test_releases_that_fail_or_stop(self):
        ok = {"overall": "ok", "reasons": []}
        failed = {**ok, "release": {"last_train": {"outcome": "failed", "at": "2027-01-01T20:30:00Z"}}}
        self.assertIn("failed", self.run_at(site(status=failed), {})[0][0])
        old = {**ok, "release": {"last_train": {"outcome": "no_change", "at": "2026-12-30T20:30:00Z"}}}
        self.assertIn("has not run for", self.run_at(site(status=old), {})[0][0])

    def test_an_unhealthy_server_and_an_unreadable_part(self):
        bad = {"overall": "failing", "reasons": [{"text": "worker heartbeat 900 s old"}], "release": {}}
        get = site(status=bad, datasets=alerts.Unreachable("/v2/status/datasets answers HTTP 500"))
        *_, state = self.run_at(get, {})
        new, *_ = self.run_at(get, state, 1)
        self.assertEqual(len(new), 2)
        self.assertTrue(any("worker heartbeat 900 s old" in n for n in new))

    def test_the_message_fits_and_names_what_it_is(self):
        text = alerts.message([f"source {k}: " + "x" * 150 for k in range(60)], [], ["old one"])
        self.assertLess(len(text), 4096)
        self.assertIn("🔴 Needs attention", text)
        self.assertIn("… and more", text)
        self.assertTrue(text.endswith("/status"))

    def test_an_error_of_telegram_never_shows_the_token(self):
        real = alerts.urllib.request.urlopen

        def refuse(req, timeout):
            raise alerts.urllib.error.URLError(f"cannot open {req.full_url}")

        alerts.urllib.request.urlopen = refuse
        try:
            with self.assertRaises(SystemExit) as e:
                alerts.send({"token": "123:secret", "chat_id": 1}, "hello")
        finally:
            alerts.urllib.request.urlopen = real
        self.assertNotIn("secret", str(e.exception))


if __name__ == "__main__":
    unittest.main()
