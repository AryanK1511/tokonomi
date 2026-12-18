"""Exercise the companion in a temporary home without registering a real job."""
import json
from pathlib import Path
import plistlib
import runpy
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

# The Rust harness sets cwd to the repository's macos directory.
sys.path.insert(0, str(Path.cwd()))
import refresh
import test_refresh


class Installation(unittest.TestCase):
    def test_bundled_logos_match_integration_assets(self):
        source = Path("../crates/integrations/src")
        logos = list(source.glob("*/logo.png"))
        self.assertTrue(logos)
        with tempfile.TemporaryDirectory() as tmp:
            subprocess.run(["bash", "logos.sh", str(source), tmp], check=True)
            for logo in logos:
                bundled = Path(tmp) / (logo.parent.name + ".png")
                self.assertEqual(bundled.read_bytes(), logo.read_bytes())

    def test_reinstall_keeps_one_job_and_preserves_usage(self):
        with tempfile.TemporaryDirectory() as tmp, patch("pathlib.Path.home", return_value=Path(tmp)), \
                patch("shutil.which", return_value="/bin/tokonomi"), \
                patch("subprocess.run") as run, patch.object(sys, "argv", ["schedule.py"]):
            home = Path(tmp)
            db = home / ".local/share/tokonomi/tokonomi.sqlite"
            db.parent.mkdir(parents=True)
            db.write_bytes(b"existing usage")
            run.return_value.returncode = 1
            runpy.run_path("schedule.py")
            run.return_value.returncode = 0
            runpy.run_path("schedule.py")
            jobs = list((home / "Library/LaunchAgents").glob("*.plist"))
            self.assertEqual(len(jobs), 1)
            job = plistlib.loads(jobs[0].read_bytes())
            self.assertEqual(job["StartInterval"], 300)
            self.assertEqual(job["WatchPaths"], [str(home / ".local/share/tokonomi-widget/preferences")])
            self.assertEqual(job["ProgramArguments"][-2:], ["/bin/tokonomi", "--scheduled"])
            commands = [call.args[0] for call in run.call_args_list]
            self.assertEqual(sum(cmd[:2] == ["launchctl", "bootstrap"] for cmd in commands), 1)
            self.assertEqual(sum(cmd[1].endswith("/refresh.py") for cmd in commands), 2)
            self.assertEqual(db.read_bytes(), b"existing usage")

    def test_installer_verifies_before_replacing_the_app(self):
        script = Path("build.sh").read_text()
        steps = ["codesign --verify", 'ditto -c -k --keepParent "$dest"', 'mv "$app" "$dest"',
                 "pluginkit -a", "python3 schedule.py"]
        positions = [script.index(step) for step in steps]
        self.assertEqual(positions, sorted(positions))
        self.assertNotIn("brew upgrade", script)

    def test_sandbox_permissions(self):
        key = "com.apple.security.temporary-exception.files.home-relative-path."
        for target in ("Host", "Usage"):
            perms = plistlib.loads(Path(target + ".entitlements").read_bytes())
            self.assertTrue(perms["com.apple.security.app-sandbox"])
            self.assertEqual(perms[key + "read-only"], ["/.local/share/tokonomi-widget/usage.json"])
            expected = ["/.local/share/tokonomi-widget/preferences/"] if target == "Host" else []
            self.assertEqual(perms.get(key + "read-write", []), expected)


class Usage(unittest.TestCase):
    def test_catalog_uses_hub_paths_and_retains_names_on_failure(self):
        with tempfile.TemporaryDirectory() as tmp, patch("subprocess.check_output") as helper:
            root = Path(tmp).resolve()
            binary = root / "MacOS/widget_catalog"
            binary.parent.mkdir()
            binary.touch()
            config = root / "custom/config.json"
            config.parent.mkdir()
            config.write_text('{"db_path":"unused"}')
            args = ["tokonomi", "hub", "serve", "--config", str(config), "--db", "hub.sqlite"]
            with patch.object(refresh, "__file__", str(root / "Resources/refresh.py")):
                helper.return_value = '{"codex":"OpenAI Codex","idle":"Idle Tool"}'
                catalog = refresh.tool_catalog({}, args, {})
                self.assertEqual(helper.call_args.args[0], [binary, config.parent, "hub.sqlite"])
                self.assertEqual(catalog["idle"], "Idle Tool")
                previous = {"catalog": catalog}
                helper.return_value = '{"idle":{"credentials":"private"}}'
                self.assertEqual(refresh.tool_catalog({}, args, previous), catalog)
                helper.side_effect = subprocess.TimeoutExpired("catalog", 10)
                self.assertEqual(refresh.tool_catalog({}, args, previous), catalog)

    def test_snapshot_is_private_and_excludes_non_aggregate_data(self):
        report = {"breakdowns": [{"key": "codex", "cost_nanodollars": 10, "total_tokens": 25,
                                  "session_id": "private"}], "unpriced_events": 0,
                  "transcript": "private", "credentials": "private", "unresolved_repairs": ["codex"]}
        with tempfile.TemporaryDirectory() as tmp, patch("pathlib.Path.home", return_value=Path(tmp)), \
                patch("refresh.collector_warning", return_value=None), patch("subprocess.run"), \
                patch("subprocess.check_output", return_value=json.dumps(report)) as cli:
            refresh.refresh("tokonomi")
            self.assertEqual(cli.call_args.args[0][:6],
                             ["tokonomi", "local", "--no-scan", "--json", "--by", "tool"])
            target = Path(tmp) / ".local/share/tokonomi-widget/usage.json"
            self.assertEqual(target.stat().st_mode & 0o077, 0)
            data = json.loads(target.read_bytes())
            self.assertNotIn("private", target.read_text())
            self.assertEqual(data["warning"], "Check collection")
            self.assertEqual((data["period"], data["showTokens"]), ("30d", False))
            self.assertEqual(set(data["periods"]), {"today", "7d", "month"})
            self.assertEqual(len({call.args[0][-1] for call in cli.call_args_list}), 1)
            prefs = target.parent / "preferences"
            prefs.mkdir()
            (prefs / "display.json").write_text('{"period":"7d","showTokens":true}')
            refresh.refresh("tokonomi", scheduled=True)
            updated = json.loads(target.read_bytes())
            self.assertEqual(set(updated["periods"]), {"today", "30d", "month"})
            self.assertEqual((updated["period"], updated["showTokens"]), ("7d", True))

    @unittest.skipUnless(sys.platform == "darwin", "requires WidgetKit")
    def test_native_snapshot_reader(self):
        with tempfile.TemporaryDirectory() as tmp:
            binary = Path(tmp) / "check"
            subprocess.run(["swiftc", "Shared.swift", "Widget.swift",
                            str(Path(__file__).with_name("CompanionChecks.swift")), "-o", binary],
                           check=True)
            subprocess.run([binary], check=True)


if __name__ == "__main__":
    suite = unittest.defaultTestLoader.loadTestsFromName(sys.argv[1], sys.modules[__name__])
    if sys.argv[1] == "Usage":
        suite.addTests(unittest.defaultTestLoader.loadTestsFromModule(test_refresh))
    sys.exit(not unittest.TextTestRunner().run(suite).wasSuccessful())
