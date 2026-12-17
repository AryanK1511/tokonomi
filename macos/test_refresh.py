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
