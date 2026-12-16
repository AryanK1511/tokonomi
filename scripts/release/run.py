"""Native build, package smoke test and maintainer commands. Requires Python 3.11+."""
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import shutil
import socket
import subprocess
import sys
import tarfile
import tempfile
import time
import tomllib
import urllib.request
import zipfile

ROOT = Path(__file__).resolve().parents[2]
TARGET = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target")).resolve()
REPO = "AryanK1511/tokonomi"
EXE = "tokonomi.exe" if os.name == "nt" else "tokonomi"
VERSION = tomllib.loads((ROOT / "Cargo.toml").read_text())["workspace"]["package"]["version"]
NUM = r"(0|[1-9][0-9]*)"
LABEL = re.compile(rf"{NUM}\.{NUM}\.{NUM}(?:-rc\.([1-9][0-9]*))?")


def require(condition, message):
    if not condition:
        raise SystemExit(message)


def version(label):
    match = LABEL.fullmatch(label)
    require(match, f"Invalid release label {label!r}")
    a, b, c, rc = match.groups()
    return int(a), int(b), int(c), rc is None, int(rc or 0)


def run(*cmd, capture=False, **kwargs):
    # Windows launches the pnpm shim through its absolute path.
    args = [shutil.which(str(cmd[0])) or cmd[0], *cmd[1:]]
    result = subprocess.run(args, text=True, stdout=subprocess.PIPE if capture else None, **kwargs)
    require(result.returncode == 0, "Failed: " + " ".join(map(str, cmd[:4])))
    return (result.stdout or "").strip()


def gh(*args):
    return run("gh", *args, capture=True)


def history():
    pages = json.loads(gh("api", f"repos/{REPO}/releases?per_page=100", "--paginate", "--slurp"))
    releases = {}
    for page in pages:
        for row in page:
            tag = row["tag_name"]
            label = tag.removeprefix("v")
            if tag.startswith("v") and LABEL.fullmatch(label) and not row["draft"] and row["prerelease"] != version(label)[3]:
                releases[label] = row
    return releases


def eligible(target, releases):
    v = version(target)
    require(v[3] and all(version(old) < v for old in releases if version(old)[3]),
            f"Target {target} must exceed all stable versions")


def check_pin():
    key = (ROOT / "scripts/release/public-key.b64").read_text().strip()
    require(key and key != "UNCONFIGURED" and all(
        key in (ROOT / script).read_text() for script in ["install.sh", "install.ps1"]
    ), "Pin the release public key first. See scripts/release/README.md")


def list_releases():
    releases = history()
    if not releases:
        print("No published releases")
        return
    ordered = sorted(releases, key=version, reverse=True)
    stable = next((s for s in ordered if version(s)[3]), None)
    for label in ordered:
        entry = releases[label]
        marker = "*" if label in (ordered[0], stable) else " "
        channel = "stable" if version(label)[3] else "rc"
        print(marker, channel, label, entry["target_commitish"], entry["html_url"])


def dispatch(action, label=""):
    check_pin()
    releases = history()
    if action == "rc":
        eligible(VERSION, releases)
        require(not run("git", "status", "--porcelain", capture=True), "Commit your changes first")
        run("git", "fetch", "origin", "main")
        head = run("git", "rev-parse", "HEAD", capture=True)
        require(head == run("git", "rev-parse", "FETCH_HEAD", capture=True), "Checkout must match origin/main")
    else:
        require(label in releases and version(label)[3] == (action == "homebrew"), "Wrong release type or unpublished version")
        if action == "promote":
            eligible(label.split("-")[0], releases)
        head = ""
    run("gh", "workflow", "run", "release.yml", "--repo", REPO, "--ref", "main",
        "-f", f"action={action}", "-f", f"label={label}", "-f", f"commit={head}")


def host():
    system = {"Darwin": "macos", "Linux": "linux", "Windows": "windows"}[platform.system()]
    arch = {"arm64": "arm64", "aarch64": "arm64", "x86_64": "x64", "amd64": "x64"}[platform.machine().lower()]
    require(system != "windows" or arch == "x64", "Unsupported Windows CPU")
    return f"{system}-{arch}"


def isolated(home):
    env = os.environ.copy()
    for key in list(env):
        if key.startswith(("TOKONOMI_", "GH_", "GITHUB_", "XDG_")):
            env.pop(key)
    env.update(HOME=str(home), USERPROFILE=str(home), LOCALAPPDATA=str(home / "AppData"),
               XDG_CACHE_HOME=str(home / ".cache"), XDG_CONFIG_HOME=str(home / ".config"),
               XDG_DATA_HOME=str(home / ".local/share"))
    for key, default in [("CARGO_HOME", ".cargo"), ("RUSTUP_HOME", ".rustup")]:
        env.setdefault(key, str(Path.home() / default))
    return env


def gates():
    with tempfile.TemporaryDirectory() as tmp:
        env = isolated(Path(tmp))
        run("bash", "scripts/hooks/verify.sh", env=env)
        run("just", "web-test", env=env)
        run("pnpm", "-C", "web", "typecheck", env=env)


def build():
    require(version(VERSION)[3], "Expected a stable workspace version")
    run("just", "web-build")
    require((ROOT / "web/dist/index.html").is_file(), "Dashboard build missing")
    run("cargo", "build", "--locked", "--release", "-p", "tokonomi-cli", "--bin", "tokonomi")
    exe = TARGET / "release" / EXE
    out = TARGET / "dist"
    out.mkdir(parents=True, exist_ok=True)
    archive = out / (f"tokonomi-{host()}" + (".zip" if os.name == "nt" else ".tar.gz"))
    if os.name == "nt":
        with zipfile.ZipFile(archive, "w") as z:
            z.write(exe, EXE)
    else:
        with tarfile.open(archive, "w:gz") as t:
            t.add(exe, EXE)
    print(archive)
    return archive


def smoke(archive):
    with tempfile.TemporaryDirectory() as tmp:
        home = Path(tmp)
        env = isolated(home)
        exe = (home / ("AppData/Tokonomi/bin" if os.name == "nt" else ".local/bin") / EXE)
        exe.parent.mkdir(parents=True)
        if os.name == "nt":
            with zipfile.ZipFile(archive) as z:
                binary = z.read(EXE)
        else:
            with tarfile.open(archive) as t:
                binary = t.extractfile(EXE).read()
        exe.write_bytes(binary)
        exe.chmod(0o755)
        commit = run("git", "rev-parse", "HEAD", capture=True)
        label = run(exe, "--version", capture=True, env=env)
        require(label == f"tokonomi {VERSION} ({commit[:12]})", f"Unexpected version {label}")
        run(exe, "--help", env=env, capture=True)
        if os.name != "nt":
            # brew test invokes the Cellar binary directly. Users run the linked command.
            candidate = f"{VERSION}-rc.1"
            keg = home / "Cellar/tokonomi-rc" / candidate
            (keg / "bin").mkdir(parents=True)
            (keg / "libexec").mkdir()
            (keg / "bin/tokonomi").hardlink_to(exe)
            (keg / "libexec/release.json").write_text(json.dumps(dict(label=candidate,
                platform=host(), commit=commit, sha256=hashlib.sha256(binary).hexdigest())))
            link = home / "bin/tokonomi"
            link.parent.mkdir()
            link.symlink_to(keg / "bin/tokonomi")
            require(run(link, "--version", capture=True, env=env) == f"tokonomi {candidate} ({commit[:12]})",
                    "Homebrew symlink lost the candidate label")
            result = subprocess.run([link, "upgrade", "rc"], env=env, capture_output=True, text=True)
            require(result.returncode != 0 and result.stderr.strip().endswith("brew upgrade tokonomi-rc"),
                    "Homebrew symlink did not preserve package ownership")
        (exe.parent / "release.json").write_text(json.dumps(dict(label=VERSION, platform=host(),
            commit=commit, sha256=hashlib.sha256(binary).hexdigest())))
        (exe.parent / ".tokonomi-installed").write_text("")
        with socket.socket() as sock:
            sock.bind(("127.0.0.1", 0))
            url = f"http://127.0.0.1:{sock.getsockname()[1]}"
        cfg = home / ".config/tokonomi/config.json"
        cfg.parent.mkdir(parents=True)
        cfg.write_text(json.dumps({"hub": {"server": {"url": url}}}))
        run(exe, "local", "--no-scan", env=env, capture=True)
        with subprocess.Popen([exe, "hub", "serve", "--no-scan"], cwd=home, env=env) as hub:
            try:
                fetch = urllib.request.build_opener(urllib.request.ProxyHandler({})).open
                for _ in range(100):
                    require(hub.poll() is None, "Packaged Hub exited")
                    try:
                        with fetch(url, timeout=2) as response:
                            html = response.read()
                        break
                    except OSError:
                        time.sleep(.1)
                else:
                    raise SystemExit("Packaged Hub did not answer")
                require(html == (ROOT / "web/dist/index.html").read_bytes(), "Placeholder or stale dashboard")
                assets = set(re.findall(r'"/(assets/[^"]+)"', html.decode()))
                require(any(name.endswith(".js") for name in assets), "Missing application scripts")
                for name in assets:
                    with fetch(f"{url}/{name}", timeout=5) as response:
                        require(response.read() == (ROOT / "web/dist" / name).read_bytes(), f"Missing or stale {name}")
            finally:
                if hub.poll() is None:
                    hub.terminate()
                    try:
                        hub.wait(10)
                    except subprocess.TimeoutExpired:
                        hub.kill()
        run(exe, "uninstall", env=env)
        for _ in range(50):
            if not exe.exists():
                break
            time.sleep(.1)
        require(not list(exe.parent.iterdir()), "Uninstall left package files behind")
        print(f"Verified {label} on {host()} with {len(assets)} dashboard assets")
        return binary


def main(command, *args):
    if command == "dispatch":
        dispatch(*args)
    elif command == "list":
        list_releases()
    elif command == "build":
        build()
    elif command == "check":
        eligible(VERSION, history())
        gates()
        smoke(build())
    elif command == "gates":
        gates()
    elif command == "native":
        require(args == (host(),), "Runner does not match requested platform")
        binary = smoke(build())
        out = ROOT / "native"
        out.mkdir(exist_ok=True)
        (out / f"tokonomi-{host()}.bin").write_bytes(binary)
    else:
        raise SystemExit("Unknown release command")


if __name__ == "__main__":
    main(*sys.argv[1:])
