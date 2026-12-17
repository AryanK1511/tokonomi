"""Pass only tool aggregates to the widget host. No Hub login required."""
import base64
import datetime
import json
from pathlib import Path
import re
import subprocess
import sys
import time
import tempfile

since = datetime.date.today() - datetime.timedelta(days=29)
report = json.loads(subprocess.check_output([
    sys.argv[1], "local", "--no-scan", "--json", "--by", "tool", "--since", str(since)
]))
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
data = dict(date=time.time(), tools=tools, partial=bool(report["unpriced_events"]))
host = Path(__file__).parent.parent / "MacOS" / "Tokonomi"
folder = Path.home() / ".local/share/tokonomi-widget"
folder.mkdir(mode=0o700, parents=True, exist_ok=True)
with tempfile.NamedTemporaryFile(mode="w", dir=folder, delete=False) as stream:
    json.dump(data, stream)
Path(stream.name).replace(folder / "usage.json")
subprocess.run([host, "--refresh"], check=True)
