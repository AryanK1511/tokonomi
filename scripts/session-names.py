"""Export title metadata only. Redirect stdout to a private JSON file."""
import json
import os
from pathlib import Path

home = Path.home()
names = {"codex": {}, "claude_code": {}}
custom = {}
index = Path(os.getenv("CODEX_HOME", home / ".codex")) / "session_index.jsonl"
projects = Path(os.getenv("CLAUDE_CONFIG_DIR", home / ".claude")) / "projects"


def records(path, titles_only=False):
    if not path.is_file() or path.is_symlink():
        return
    with path.open("rb") as stream:
        for line in stream:
            if titles_only and b'-title"' not in line:
                continue
            try:
                row = json.loads(line)
            except (ValueError, RecursionError):
                continue
            if isinstance(row, dict):
                yield row


def remember(target, key, value):
    if isinstance(key, str) and isinstance(value, str) and value.strip():
        target[key] = value.strip()[:200]


for row in records(index):
    remember(names["codex"], row.get("id"), row.get("thread_name"))
for path in projects.glob("*/*.jsonl"):
    for row in records(path, True):
        if row.get("type") == "custom-title":
            remember(custom, row.get("sessionId"), row.get("customTitle"))
        elif row.get("type") == "ai-title":
            remember(names["claude_code"], row.get("sessionId"), row.get("aiTitle"))
names["claude_code"].update(custom)
print(json.dumps(names))
