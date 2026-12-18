"""Publish local aggregates for the Mac widget without Hub credentials."""
from datetime import datetime, timedelta, timezone
from zoneinfo import ZoneInfo
import json
import os
import plistlib
from urllib.parse import urlsplit
from pathlib import Path
import subprocess
import sys
import tempfile


def report_args(now, period="30d", zone=None):
    if period in ("today", "month"):
        local = now.astimezone(ZoneInfo(zone)) if zone else now.astimezone()
        midnight = datetime.combine(local.date(), datetime.min.time())
        if period == "month":
            midnight = midnight.replace(day=1)
        # Resolve the offset at midnight, including on clock-change days.
        if zone:
            midnight = midnight.replace(tzinfo=ZoneInfo(zone))
        since = midnight.astimezone(timezone.utc)
    else:
        # The Hub uses [now + 1us - duration, now + 1us). The CLI includes both ends.
        since = now - timedelta(days=7 if period == "7d" else 30) + timedelta(microseconds=1)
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


def hub_arguments():
    # The managed Hub can use a different config from the local CLI.
    plist = Path.home() / "Library/LaunchAgents/sh.tokonomi.hub.plist"
    try:
        args = plistlib.loads(plist.read_bytes()).get("ProgramArguments", [])
    except FileNotFoundError:
        return []
    except (OSError, plistlib.InvalidFileException, ValueError):
        return []
    if not isinstance(args, list) or args[1:3] != ["hub", "serve"]:
        return []
    return args


def hub_settings(config, args=None):
    if args is None:
        args = hub_arguments()
    if not args:
        return config.get("hub") or {}, False
    if "--config" in args:
        index = args.index("--config") + 1
        if index >= len(args) or not Path(args[index]).is_file():
            return {}, False
        config = load(Path(args[index]))
    hub = config.get("hub") or {}
    return hub, "--no-scan" not in args and hub.get("local_collection", True)


def tool_catalog(config, args, previous):
    helper = Path(__file__).resolve().parent.parent / "MacOS" / "widget_catalog"
    if not helper.is_file():
        return previous.get("catalog", {})
    directory = Path.home() / ".config/tokonomi"
    try:
        if "--config" in args:
            path = Path(args[args.index("--config") + 1])
            directory, config = path.parent, load(path)
        db = config.get("db_path") or Path.home() / ".local/share/tokonomi/tokonomi.sqlite"
        if "--db" in args:
            db = args[args.index("--db") + 1]
        catalog = json.loads(subprocess.check_output([helper, directory, db], timeout=10))
        if isinstance(catalog, dict) and all(isinstance(name, str) for name in catalog.values()):
            return catalog
    except (OSError, IndexError, ValueError, subprocess.SubprocessError):
        pass
    # A busy store must not erase the picker or prevent fresh usage reports.
    return previous.get("catalog", {})


def dashboard_url(hub):
    default = "http://127.0.0.1:7742"
    # HTTPS uses the Hub's default local listener behind a reverse proxy (R-CFG-7).
    try:
        url = urlsplit((hub.get("server") or {}).get("url", default))
        if (url.scheme == "http" and url.hostname in ("127.0.0.1", "localhost", "::1")
                and url.username is None and url.path in ("", "/") and not url.query and not url.fragment):
            host = "[::1]" if url.hostname == "::1" else url.hostname
            return f"http://{host}:{url.port if url.port is not None else 80}"
    except ValueError:
        pass
    return default


def collector_warning(hub_collects):
    # A fresh CLI report alone says nothing about the collection service.
    jobs = subprocess.run(["/bin/launchctl", "list"], text=True, capture_output=True)
    if jobs.returncode:
        return None
    services = {"sh.tokonomi.agent"}
    if hub_collects:
        services.add("sh.tokonomi.hub")
    enabled = [line.split() for line in jobs.stdout.splitlines()
               if line.split() and line.split()[-1] in services]
    if any(job[0].isdigit() for job in enabled):
        return None
    return "Collector stopped" if enabled else "Check collection"


def summarize(report, now, warning, period, tokens):
    tools = [dict(id=row["key"], name=row["key"].replace("_", " ").title(),
                  cost=int(row["cost_nanodollars"]) / 1e9, tokens=int(row["total_tokens"]),
                  partial=row.get("pricing_status") == "partial",
                  unavailable=row.get("pricing_status") == "unavailable")
             for row in report["breakdowns"]]
    tools.sort(key=lambda tool: -tool["tokens" if tokens else "cost"])
    if report.get("unresolved_repairs"):
        warning = "Check collection"
    return dict(date=now.timestamp(), tools=tools, partial=bool(report["unpriced_events"]),
                warning=warning, period=period, showTokens=tokens)


def refresh(cli, scheduled=False):
    home = Path.home()
    config = load(home / ".config/tokonomi/config.json")
    folder = home / ".local/share/tokonomi-widget"
    folder.mkdir(mode=0o700, parents=True, exist_ok=True)
    target = folder / "usage.json"
    previous = load(target)
    if not isinstance(previous.get("date"), (float, int)):
        previous = {}
    now = datetime.now(timezone.utc)
    service = hub_arguments()
    hub, collects = hub_settings(config, service)
    warning = collector_warning(collects)
    dashboard = dashboard_url(hub)
    options = load(folder / "preferences/display.json")
    period = options.get("period", "30d")
    periods = ("today", "7d", "30d", "month")
    if period not in periods:
        period = "30d"
    tokens = options.get("showTokens") is True
    windows = {key: report_args(now, key, config.get("reporting_time_zone")) for key in periods}
    midnight = datetime.fromisoformat(windows["today"][-3]).timestamp()
    if (scheduled and previous.get("date", 0) >= midnight
            and previous.get("period") == period and previous.get("showTokens") == tokens
            and set(previous.get("periods", {})) == set(periods) - {period}
            and dashboard == previous.get("dashboardURL")
            and warning == previous.get("warning")
            and not needs_report(home, config, previous, now)):
        return
    # All widgets read the same atomic snapshot. Reuse matching windows on the first of a month.
    reports = {}
    summaries = {}
    for key, args in windows.items():
        since = args[-3]
        if since not in reports:
            reports[since] = json.loads(subprocess.check_output([cli, *args], timeout=120))
        summaries[key] = summarize(reports[since], now, warning, key, tokens)
    data = summaries.pop(period)
    data["periods"] = {key: {field: summary[field] for field in ("tools", "partial", "warning")}
                       for key, summary in summaries.items()}
    data["dashboardURL"] = dashboard
    data["catalog"] = tool_catalog(config, service, previous)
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
