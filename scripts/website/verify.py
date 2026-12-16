"""Verify the public website in a disposable copy. Requires Python 3.9+."""

import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile


ROOT = Path(__file__).resolve().parents[2]
PNPM_VERSION = "12.28.0"
EXCLUDED = {
    ".git", ".next", ".source", ".vercel", "node_modules", "out",
    "dist", "coverage", ".pnpm-store", ".turbo",
}


def copy_filter(directory, names):
    ignored = []
    for name in names:
        if name in EXCLUDED or name.startswith(".env") or name.endswith(".tsbuildinfo"):
            ignored.append(name)
        elif (Path(directory) / name).is_symlink():
            raise ValueError(f"Website source must be self-contained; symlink: {Path(directory) / name}")
    return ignored


def run(command, cwd, env, capture=False):
    print("+ " + " ".join(command), flush=True)
    return subprocess.run(
        [shutil.which(command[0]) or command[0], *command[1:]],
        cwd=cwd, env=env, check=True, text=True,
        stdout=subprocess.PIPE if capture else None,
    ).stdout


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--source", type=Path, default=ROOT / "website",
        help="Website source directory (default: this checkout's website/)",
    )
    args = parser.parse_args()
    source = args.source.resolve()
    for name in ("package.json", "pnpm-lock.yaml"):
        if not (source / name).is_file():
            raise ValueError(f"Missing {source / name}; supply a complete website with --source")

    with tempfile.TemporaryDirectory(prefix="tokonomi-website-") as temporary:
        workspace = Path(temporary)
        site = workspace / "website"
        shutil.copytree(source, site, ignore=copy_filter)
        package = json.loads((site / "package.json").read_text())
        if package.get("packageManager") != f"pnpm@{PNPM_VERSION}":
            raise ValueError(f"website/package.json must pin pnpm@{PNPM_VERSION}")
        for script in ("typecheck", "build", "test"):
            if not package.get("scripts", {}).get(script):
                raise ValueError(f"website/package.json is missing the {script} script")

        home = workspace / "home"
        home.mkdir()
        env = os.environ.copy()
        env.pop("NODE_ENV", None)
        env.update({
            "HOME": str(home), "XDG_CONFIG_HOME": str(home / ".config"),
            "XDG_CACHE_HOME": str(home / ".cache"),
            "XDG_DATA_HOME": str(home / ".local/share"),
            "NPM_CONFIG_USERCONFIG": os.devnull,
            "CI": "1", "NEXT_TELEMETRY_DISABLED": "1",
        })
        node_version = run(["node", "--version"], site, env, capture=True).strip()
        if not node_version.startswith("v24."):
            raise ValueError(f"Node 24 is required; found {node_version}")
        pnpm_version = run(["pnpm", "--version"], site, env, capture=True).strip()
        if pnpm_version != PNPM_VERSION:
            raise ValueError(f"pnpm {PNPM_VERSION} is required; found {pnpm_version}")
        print(f"Verifying {source} with Node {node_version}, pnpm {pnpm_version}", flush=True)
        run(["pnpm", "install", "--frozen-lockfile"], site, env)
        run(["pnpm", "typecheck"], site, env)
        run(["pnpm", "build"], site, env)
        run(["pnpm", "test"], site, env)
    print("Website verification passed. Temporary source, home and build output removed.")


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        print(f"Website verification failed: {error}", file=sys.stderr)
        sys.exit(1)
