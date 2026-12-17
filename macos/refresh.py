"""Publish local aggregates for the Mac widget without Hub credentials."""
from datetime import datetime, timedelta, timezone
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile


def report_args(now):
    # The Hub uses [now + 1us - 30 days, now + 1us). The CLI includes both ends.
    since = now - timedelta(days=30) + timedelta(microseconds=1)
    return ["local", "--no-scan", "--json", "--by", "tool",
            "--since", since.isoformat(), "--until", now.isoformat()]


def load(path):
    try:
        with path.open() as stream:
            value = json.load(stream)
        return value if isinstance(value, dict) else {}
    except (OSError, ValueError):
        return {}


def changed_since(path, timestamp):
    try:
        return path.stat().st_mtime >= timestamp
    except FileNotFoundError:
        return False


def needs_report(home, config, previous, now):
    # Check the writer's files without opening SQLite. Even idle rolling windows expire.
    last = previous.get("date", 0)
    if not isinstance(last, (int, float)) or not 0 <= now.timestamp() - last < 1800:
        return True
    db = Path(config.get("db_path") or home / ".local/share/tokonomi/tokonomi.sqlite")
    return (not db.is_file() or changed_since(db, last)
            or changed_since(Path(str(db) + "-wal"), last)
            or changed_since(home / ".config/tokonomi/config.json", last))


def collector_warning(config):
    # A fresh CLI report alone says nothing about the collection service.
    jobs = subprocess.run(["/bin/launchctl", "list"], text=True, capture_output=True)
    if jobs.returncode:
        return None
    services = {"sh.tokonomi.agent"}
    if config.get("hub", {}).get("local_collection", True):
        services.add("sh.tokonomi.hub")
    enabled = [line.split() for line in jobs.stdout.splitlines()
               if line.split() and line.split()[-1] in services]
    if any(job[0].isdigit() for job in enabled):
        return None
    return "Collector stopped" if enabled else "Check collection"


def summarize(report, now, warning):
    tools = [dict(id=row["key"], name=row["key"].replace("_", " ").title(),
                  cost=int(row["cost_nanodollars"]) / 1e9)
             for row in report["breakdowns"]]
    tools.sort(key=lambda tool: -tool["cost"])
    if report.get("unresolved_repairs"):
        warning = "Check collection"
    return dict(date=now.timestamp(), tools=tools, partial=bool(report["unpriced_events"]),
                warning=warning)


def refresh(cli, scheduled=False):
    home = Path.home()
    config = load(home / ".config/tokonomi/config.json")
    folder = home / ".local/share/tokonomi-widget"
    folder.mkdir(mode=0o700, parents=True, exist_ok=True)
    target = folder / "usage.json"
    previous = load(target)
    now = datetime.now(timezone.utc)
    warning = collector_warning(config)
    if (scheduled and warning == previous.get("warning")
            and not needs_report(home, config, previous, now)):
        return
    report = json.loads(subprocess.check_output([cli, *report_args(now)], timeout=120))
    data = summarize(report, now, warning)
    if (scheduled and 0 <= data["date"] - previous.get("date", 0) < 1800
            and data == dict(previous, date=data["date"])):
        return
    with tempfile.NamedTemporaryFile(mode="w", dir=folder, delete=False) as stream:
        json.dump(data, stream)
    os.replace(stream.name, target)
    host = Path(__file__).parent.parent / "MacOS" / "Tokonomi"
    subprocess.run([host, "--refresh"], check=True, timeout=30)


if __name__ == "__main__":
    refresh(sys.argv[1], "--scheduled" in sys.argv[2:])
