"""Publish local aggregates for the Mac widget without Hub credentials."""
from datetime import datetime, timedelta, timezone
import base64
import json
from pathlib import Path
import re
import subprocess
import sys
import tempfile


def report_args(now):
    # The Hub uses [now + 1us - 30 days, now + 1us). The CLI includes both ends.
    since = now - timedelta(days=30) + timedelta(microseconds=1)
    return ["local", "--no-scan", "--json", "--by", "tool",
            "--since", since.isoformat(), "--until", now.isoformat()]


def refresh(cli):
    now = datetime.now(timezone.utc)
    report = json.loads(subprocess.check_output([cli, *report_args(now)]))
    tools = []
    for row in report["breakdowns"]:
        key = row["key"]
        icon = None
        if re.fullmatch("[a-z0-9_-]+", key):
            path = Path(__file__).parent / (key + ".png")
            if path.is_file():
                icon = base64.b64encode(path.read_bytes()).decode()
        tools.append(dict(id=key, name=key.replace("_", " ").title(),
                          cost=int(row["cost_nanodollars"]) / 1e9, icon=icon))
    tools.sort(key=lambda tool: -tool["cost"])
    data = dict(date=now.timestamp(), tools=tools, partial=bool(report["unpriced_events"]))
    host = Path(__file__).parent.parent / "MacOS" / "Tokonomi"
    folder = Path.home() / ".local/share/tokonomi-widget"
    folder.mkdir(mode=0o700, parents=True, exist_ok=True)
    with tempfile.NamedTemporaryFile(mode="w", dir=folder, delete=False) as stream:
        json.dump(data, stream)
    Path(stream.name).replace(folder / "usage.json")
    subprocess.run([host, "--refresh"], check=True)


if __name__ == "__main__":
    refresh(sys.argv[1])
