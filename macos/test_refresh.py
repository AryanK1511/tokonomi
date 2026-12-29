from datetime import datetime, timedelta, timezone
import unittest

from refresh import report_args


class WindowTests(unittest.TestCase):
    def test_rolling_month_matches_hub_to_the_microsecond(self):
        now = datetime.fromisoformat("2026-12-17T20:24:00+00:00")
        args = report_args(now)
        self.assertEqual(args[-4:], ["--since", "2026-11-17T20:24:00.000001+00:00",
                                     "--until", "2026-12-17T20:24:00+00:00"])

    def test_rolling_month_across_clock_change_and_midnight(self):
        now = datetime(2026, 11, 20, 0, 0, 0, 999999, tzinfo=timezone.utc)
        start, end = map(datetime.fromisoformat, report_args(now)[-3::2])
        self.assertEqual(end - start + timedelta(microseconds=1), timedelta(days=30))
        self.assertEqual(end, now)


class RefreshTests(unittest.TestCase):
    def test_idle_store_wal_and_expiry(self):
        from pathlib import Path
        from tempfile import TemporaryDirectory
        from refresh import needs_report
        with TemporaryDirectory() as directory:
            root = Path(directory)
            db = root / "custom.sqlite"
            db.touch()
            config = {"db_path": str(db)}
            now = datetime.now(timezone.utc)
            old = {"date": db.stat().st_mtime + 1}
            now += timedelta(seconds=5)
            self.assertFalse(needs_report(root, config, old, now))
            self.assertTrue(needs_report(root, config, old, now + timedelta(minutes=30)))
            wal = root / "custom.sqlite-wal"
            wal.touch()
            import os
            os.utime(wal, (now.timestamp(), now.timestamp()))
            self.assertTrue(needs_report(root, config, old, now))

    def test_calendar_rollover_while_app_uses_rolling_default(self):
        import tempfile
        from pathlib import Path
        from unittest.mock import patch
        from refresh import refresh
        sample = '{"breakdowns": [], "unpriced_events": 0}'
        with tempfile.TemporaryDirectory() as tmp, patch("refresh.Path.home", return_value=Path(tmp)), \
                patch("refresh.collector_warning", return_value=None), \
                patch("refresh.subprocess.check_output", return_value=sample) as cli, \
                patch("refresh.subprocess.run"), patch("refresh.needs_report", return_value=False), \
                patch("refresh.datetime", wraps=datetime) as clock:
            config = Path(tmp) / ".config/tokonomi/config.json"
            config.parent.mkdir(parents=True)
            config.write_text('{"reporting_time_zone":"UTC"}')
            clock.now.return_value = datetime(2026, 11, 30, 23, 59, tzinfo=timezone.utc)
            refresh("tokonomi")
            self.assertEqual(cli.call_count, 4)
            refresh("tokonomi", scheduled=True)
            self.assertEqual(cli.call_count, 4)
            clock.now.return_value += timedelta(minutes=2)
            refresh("tokonomi", scheduled=True)
            # Today and This month share one report on the first day.
            self.assertEqual(cli.call_count, 7)

    def test_keep_last_good_data_and_skip_redundant_reload(self):
        import json
        import tempfile
        from pathlib import Path
        from unittest.mock import patch
        from refresh import refresh
        sample = json.dumps({"breakdowns": [{"key": "codex", "cost_nanodollars": 42, "total_tokens": 8}],
                             "unpriced_events": 0})
        with tempfile.TemporaryDirectory() as tmp, patch("refresh.Path.home", return_value=Path(tmp)), \
                patch("refresh.collector_warning", return_value=None), \
                patch("refresh.subprocess.check_output", return_value=sample) as cli, \
                patch("refresh.subprocess.run") as reload:
            refresh("tokonomi")
            target = Path(tmp) / ".local/share/tokonomi-widget/usage.json"
            before = target.read_bytes()
            self.assertNotIn(b"icon", before)
            self.assertEqual(json.loads(before)["dashboardURL"], "http://127.0.0.1:7742")
            refresh("tokonomi", scheduled=True)
            reload.assert_called_once()
            cli.side_effect = [sample, TimeoutError()]
            with self.assertRaises(TimeoutError):
                refresh("tokonomi")
            self.assertEqual(before, target.read_bytes())

    def test_collector_stopped_even_when_report_succeeds(self):
        from unittest.mock import patch
        from refresh import collector_warning
        with patch("refresh.subprocess.run") as run:
            run.return_value.returncode = 0
            run.return_value.stdout = "-\t1\tsh.tokonomi.hub\n"
            self.assertEqual(collector_warning(True), "Collector stopped")
            run.return_value.stdout = "123\t0\tsh.tokonomi.hub\n"
            self.assertIsNone(collector_warning(True))
            self.assertEqual(collector_warning(False),
                             "Check collection")

    def test_hub_service_settings_and_agent(self):
        import json
        import plistlib
        import tempfile
        from pathlib import Path
        from unittest.mock import patch
        from refresh import collector_warning, dashboard_url, hub_settings
        with tempfile.TemporaryDirectory() as tmp, patch("refresh.Path.home", return_value=Path(tmp)), \
                patch("refresh.subprocess.run") as run:
            run.return_value.returncode = 0
            run.return_value.stdout = "123 0 sh.tokonomi.hub\n"
            plist = Path(tmp) / "Library/LaunchAgents/sh.tokonomi.hub.plist"
            plist.parent.mkdir(parents=True)
            cfg = Path(tmp) / "hub.json"
            cfg.write_text(json.dumps({"hub": {"server": {"url": "http://localhost:9000/"}}}))
            args = ["tokonomi", "hub", "serve", "--config", str(cfg)]
            plist.write_bytes(plistlib.dumps({"ProgramArguments": args + ["--no-scan"]}))
            hub, collects = hub_settings({})
            self.assertEqual(dashboard_url(hub), "http://localhost:9000")
            self.assertEqual(collector_warning(collects), "Check collection")
            run.return_value.stdout += "456 0 sh.tokonomi.agent\n"
            self.assertIsNone(collector_warning(collects))
            plist.write_bytes(plistlib.dumps({"ProgramArguments": args}))
            self.assertTrue(hub_settings({})[1])
            cfg.write_text('{"hub":{"local_collection":false}}')
            self.assertFalse(hub_settings({})[1])

    def test_dashboard_follows_local_listener(self):
        from refresh import dashboard_url
        for url, expected in [
            ("http://127.0.0.1:9000", "http://127.0.0.1:9000"),
            ("http://[::1]", "http://[::1]:80"),
            ("https://hub.example", "http://127.0.0.1:7742"),
            ("http://secret@localhost:9999", "http://127.0.0.1:7742"),
        ]:
            self.assertEqual(dashboard_url({"server": {"url": url}}), expected)


class DisplayTests(unittest.TestCase):
    def test_calendar_periods_use_the_offset_at_midnight(self):
        now = datetime.fromisoformat("2026-11-01T18:00:00+00:00")
        for period in ("today", "month"):
            self.assertEqual(report_args(now, period, "America/Toronto")[-3],
                             "2026-11-01T04:00:00+00:00")
        self.assertEqual(report_args(now, "7d")[-3], "2026-10-25T18:00:00.000001+00:00")

    def test_partial_prices_are_preserved_per_tool(self):
        from refresh import summarize
        report = {"unpriced_events": 1, "breakdowns": [
            {"key": "a", "total_tokens": 10, "cost_nanodollars": 8, "pricing_status": "complete"},
            {"key": "b", "total_tokens": 20, "cost_nanodollars": 3, "pricing_status": "partial"},
        ]}
        result = summarize(report, datetime.now(timezone.utc), None, "today", False)
        self.assertEqual([row["partial"] for row in result["tools"]], [False, True])

    def test_sort_by_selected_metric_and_preserve_unknown_prices(self):
        from refresh import summarize
        report = {"unpriced_events": 1, "breakdowns": [
            {"key": "codex", "total_tokens": 500, "cost_nanodollars": 0, "pricing_status": "unavailable"},
            {"key": "pi", "total_tokens": 10, "cost_nanodollars": 1000000000, "pricing_status": "complete"},
        ]}
        now = datetime.now(timezone.utc)
        by_value = summarize(report, now, None, "today", False)
        by_tokens = summarize(report, now, None, "7d", True)
        self.assertEqual(by_value["tools"][0]["cost"], 1)
        self.assertEqual(by_tokens["tools"][0]["tokens"], 500)
        self.assertTrue(by_tokens["tools"][0]["unavailable"])
