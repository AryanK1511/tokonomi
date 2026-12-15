#!/usr/bin/env bash
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$repo_root"

python3 - "$@" <<'PY'
import re
import sys
from pathlib import Path

EARS_DOC = ".agents/skills/define-spec/ears.md"
VALID_ORACLES = {"golden", "proptest", "differential", "negative", "lint"}
EARS_STARTERS = ("The ", "When ", "While ", "Where ", "If ")
WEASEL_RE = re.compile(
    r"\b(gracefully|properly|appropriately|reasonably|quickly|fast|usually|normally|tbd|todo)\b|etc\.|and/or",
    re.IGNORECASE,
)
DEF_LINE_RE = re.compile(r"^\s*-\s+`?(?P<id>(?:R-[A-Z]+-[0-9]+|INV-[0-9]+))`?(?P<rest>.*)$")
TAG_STMT_RE = re.compile(r"^\s*\[(?P<tags>[^\]]+)\]\s*:\s*(?P<stmt>.+?)\s*$")
COVERS_LINE_RE = re.compile(r"//\s*Covers:(?P<rest>.*)$")
ID_RE = re.compile(r"\b(R-[A-Z]+-[0-9]+|INV-[0-9]+)\b")

spec_files = []
if Path("SPEC.md").is_file():
    spec_files.append(Path("SPEC.md"))
if Path("spec").is_dir():
    spec_files.extend(sorted(Path("spec").glob("**/*.md")))

if not spec_files:
    print("check-spec-links: no SPEC.md or spec/*.md found yet; skipping.")
    sys.exit(0)

spec_ids = {}
ears_errors = []

for sf in spec_files:
    for lineno, line in enumerate(sf.read_text(encoding="utf-8").splitlines(), 1):
        m = DEF_LINE_RE.match(line)
        if not m:
            continue
        rid = m.group("id")
        rest = m.group("rest")
        if rid in spec_ids:
            ears_errors.append(f"{sf}:{lineno} ({rid}): duplicate ID (first defined at {spec_ids[rid]})")
            continue
        spec_ids[rid] = f"{sf}:{lineno}"

        tm = TAG_STMT_RE.match(rest)
        if not tm:
            ears_errors.append(
                f"{sf}:{lineno} ({rid}): expected format '- `{rid}` [oracle]: <statement>'"
            )
            continue

        tags = [t.strip() for t in tm.group("tags").split(",") if t.strip()]
        invalid_tags = [t for t in tags if t not in VALID_ORACLES]
        if not tags or invalid_tags:
            ears_errors.append(
                f"{sf}:{lineno} ({rid}): invalid oracle tag(s) {invalid_tags or tags}; "
                f"allowed: {sorted(VALID_ORACLES)}"
            )

        stmt = tm.group("stmt")
        if rid.startswith("R-"):
            # Strip inline code spans so identifiers like `fast_mode` do not trigger word checks.
            prose = re.sub(r"`[^`]*`", "", stmt)
            errs = []
            if not stmt.startswith(EARS_STARTERS):
                errs.append("must start with one of: The, When, While, Where, If")
            if stmt.startswith("If ") and not re.search(r"\bthen\b", prose):
                errs.append("'If' clause must pair with 'then'")
            if not re.search(r"\bshall\b", prose):
                errs.append("missing mandatory 'shall'")
            weasel = WEASEL_RE.findall(prose)
            # Re-match full tokens for clear output (including etc. / and/or)
            weasel_hits = sorted({w.group(0) for w in WEASEL_RE.finditer(prose)})
            if weasel_hits:
                errs.append(f"forbidden weasel word(s): {', '.join(weasel_hits)}")
            if errs:
                ears_errors.append(f"{sf}:{lineno} ({rid}): {'; '.join(errs)}")

test_ids = set()
test_files = list(Path("crates").glob("*/tests/**/*.rs"))
for ext in ("ts", "tsx"):
    test_files.extend(Path("web/src").rglob(f"*.test.{ext}"))
for tf in sorted(test_files):
    for line in tf.read_text(encoding="utf-8").splitlines():
        cm = COVERS_LINE_RE.search(line)
        if cm:
            for tid in ID_RE.findall(cm.group("rest")):
                test_ids.add(tid)

untested = sorted(set(spec_ids.keys()) - test_ids)
dangling = sorted(test_ids - set(spec_ids.keys()))

status = 0
if ears_errors:
    print("FAIL: EARS lint errors in spec:", file=sys.stderr)
    for err in ears_errors:
        print(f"  {err}", file=sys.stderr)
    print(f"Refer to {EARS_DOC} for EARS rules, patterns, and examples.", file=sys.stderr)
    status = 1

if untested:
    print("FAIL: Untested spec requirements (missing '// Covers: <ID>' in Rust or web tests):", file=sys.stderr)
    for rid in untested:
        print(f"  {rid} ({spec_ids[rid]})", file=sys.stderr)
    status = 1

if dangling:
    print("FAIL: Dangling test references (not defined in SPEC.md / spec/*.md):", file=sys.stderr)
    for tid in dangling:
        print(f"  {tid}", file=sys.stderr)
    status = 1

if status == 0:
    print(f"check-spec-links: OK ({len(spec_ids)} spec IDs linted and linked).")

sys.exit(status)
PY
