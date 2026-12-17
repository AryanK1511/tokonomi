"""Print an opt-in pricing configuration fragment from a local Hub catalog."""
import argparse
import json
import sqlite3
from pathlib import Path

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("--db", type=Path, default=Path.home() / ".local/share/tokonomi/tokonomi.sqlite")
args = parser.parse_args()
db = sqlite3.connect(args.db.resolve().as_uri() + "?mode=ro", uri=True)
sources = {
    "glm-5p3": "@zai/glm-5.3",
    "glm-5p3-flash": "@zai/glm-5.3-flash",
    "deepseek-v4p1-flash-1017": "@deepseek/deepseek-flash",
    "deepseek-v4p1-flash-1214": "@deepseek/deepseek-flash",
    "gemini-4-neon": "@google/gemini-4-neon",
    "gpt-6-luna": "@openai/gpt-6-luna",
    "gpt-6.2-astra": "@openai/gpt-6.2-astra",
    "gpt-6.2-sol": "@openai/gpt-6.2-sol",
    # Keep the dated Codex auto-review estimate in the pricing engine.
    "gpt-5.6-luna": "@openai/gpt-5.6-luna",
}
rates = {}
for model, source in sources.items():
    row = db.execute(
        "SELECT card FROM rate_history WHERE model=? ORDER BY observed DESC LIMIT 1",
        (source,),
    ).fetchone()
    if row is None:
        parser.error(f"No local observation for {source}. Refresh pricing first.")
    rates[model] = json.loads(row[0])["card"]
print(json.dumps({"pricing_overrides": rates}, indent=2))
