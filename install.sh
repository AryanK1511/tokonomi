#!/bin/sh
# Run as a regular user with Python 3 and OpenSSL.
set -eu
exec python3 -I - "$@" <<'PY'
import argparse
import base64
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import shutil
import subprocess
import tarfile
import tempfile
import urllib.request

KEY = "MIIBigKCAYEA4rgO1UnidmM+L0qw3KHunvy4vVP/k3mrkmcYKU8vJ1pNBo/5mYxcTW+AyAkwv69kkv9lOgVI7S2/dQN2ST6OLhK/lPxR/JlwpdfucEaYLtU/9k/elANnxlb1tZK+vwTR9uC6DeDhuk3bgiwRfQ93OXqEHbgNm0bn2rPEvEFEbsbtTG9h0wP8hIVFk91mU8Kpw7p4Y8g8roBMwzYZOfAEGB4RtbKnqgV1jISWQ/5HQZDLMNLjKuBOjrzFpHEzKCNmHMhrHu1nvxiFLzpXbgHhkH4ebOgP5Rin3XOyXBsOAifSTxN6tNd9uyyPISiykmfMkZChqXpfKl6Gq2++Ivwp7HKM0enRMVKWxzwkAYwzEjU1iJMbxBBYoAkpcutH7SIx8NlIPGTtkPqEfv808wQO2f43BrYlEPXR81rg7/W/bSURqBoI5ygKsHtLX7Eq8j+3pFBwdV2+zwLuTMZKQcMKtIa+wN7knSa96CNS5FwkVNmf7WN/1PRThiIAuwwtE8SjAgMBAAE="
REPO = "AryanK1511/tokonomi"
grammar = re.compile(r"(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(?:-rc\.([1-9][0-9]*))?")


def require(ok, message):
    if not ok:
        raise SystemExit(message)


def fetch(url, limit=16 * 1024 * 1024):
    with urllib.request.urlopen(url, timeout=60) as response:
        data = response.read(limit + 1)
        require(len(data) <= limit, "Release download exceeded its size limit")
        return data


def select(channel):
    versions = {}
    page = 1
    while True:
        rows = json.loads(fetch(f"https://api.github.com/repos/{REPO}/releases?per_page=100&page={page}"))
        for row in rows:
            tag = row["tag_name"]
            match = grammar.fullmatch(tag[1:]) if tag.startswith("v") else None
            if not match or row["draft"]:
                continue
            a,b,c,n = match.groups()
            if bool(n) == row["prerelease"]:
                versions[(int(a), int(b), int(c), not n, int(n or 0))] = tag[1:]
        if len(rows) < 100:
            break
        page += 1
    if channel == "rc":
        require(versions and not max(versions)[3], "No active rc release")
        return versions[max(versions)]
    stable = [v for v in versions if v[3]]
    require(stable, "No stable release. Request a candidate explicitly with --channel rc.")
    return versions[max(stable)]


parser = argparse.ArgumentParser(prog="install.sh", allow_abbrev=False)
options = parser.add_mutually_exclusive_group()
options.add_argument("--channel", choices=["stable","rc"])
options.add_argument("--version")
args = parser.parse_args()
if args.version is not None:
    require(grammar.fullmatch(args.version), "Invalid release version")
os_name = {"Darwin":"macos", "Linux":"linux"}.get(platform.system())
arch = {"arm64":"arm64", "aarch64":"arm64", "x86_64":"x64"}.get(platform.machine().lower())
require(os_name and arch, "Unsupported OS or CPU")
target = f"tokonomi-{os_name}-{arch}"
home = Path.home()
dest = home / ".local/bin"
exe = dest / "tokonomi"
meta = dest / "release.json"
marker = dest / ".tokonomi-installed"
other = shutil.which("tokonomi")
if other and Path(other) != exe:
    raise SystemExit(f"Found {other}. Upgrade it or uninstall before switching.")
if exe.is_file() and marker.is_file() and not exe.is_symlink():
    os.execv(exe, [str(exe), "upgrade", args.version or args.channel or "stable"])
for path in (exe, meta, marker):
    require(not os.path.lexists(path), f"{path} already exists. Upgrade or remove the existing installation first.")
require(KEY != "UNCONFIGURED", "No pinned Tokonomi release key in this installer")
label = args.version or select(args.channel)
base = f"https://github.com/{REPO}/releases/download/v{label}/"
with tempfile.TemporaryDirectory() as tmp:
    work = Path(tmp)
    sums = fetch(base + "SHA256SUMS",65536)
    (work/"SHA256SUMS").write_bytes(sums)
    (work/"sig").write_bytes(fetch(base+"SHA256SUMS.sig",1024))
    (work/"key.der").write_bytes(base64.b64decode(KEY,validate=True))
    subprocess.run(["openssl","rsa","-RSAPublicKey_in","-inform","DER","-in","key.der","-pubout","-out","key.pem"],cwd=work,check=True)
    subprocess.run(["openssl","dgst","-sha256","-verify","key.pem","-signature","sig","SHA256SUMS"],cwd=work,check=True)
    header,*lines = sums.decode("ascii").splitlines()
    require(header == f"# tokonomi {label}", "Wrong release")
    checks = {}
    for line in lines:
        digest,name = line.split("  ")
        require(name not in checks and re.fullmatch("[0-9a-f]{64}",digest), "Invalid or duplicate checksum")
        checks[name] = digest
    def verify(data, name):
        require(hashlib.sha256(data).hexdigest()==checks.get(name),f"Invalid checksum for {name}")
    name = target+".tar.gz"
    data = fetch(base+name,268435456)
    verify(data,name)
    (work/name).write_bytes(data)
    with tarfile.open(work/name,"r:gz") as archive:
        require(sorted(archive.getnames())==["release.json","tokonomi"] and all(m.isfile() for m in archive),"Invalid archive")
        binary = archive.extractfile("tokonomi").read()
        metadata = archive.extractfile("release.json").read()
    verify(binary,target+".bin")
    verify(metadata,target+".release.json")
    info=json.loads(metadata)
    require(info["label"]==label and "tokonomi-"+info["platform"]==target and info["sha256"]==checks[target+".bin"],"Invalid metadata")

shell = Path(os.getenv("SHELL","sh")).name
profile = home / (".zshrc" if shell=="zsh" else ".bash_profile" if shell=="bash" and os_name=="macos" else ".bashrc" if shell=="bash" else ".profile")
patch = str(dest) not in os.get_exec_path()
if patch and profile.exists():
    patch = not any("PATH=" in line and str(dest) in line for line in profile.read_text().splitlines())
require(not patch or not profile.is_symlink(),f"Refusing to edit linked profile {profile}")
escaped = re.sub(r'([\\"$`])',r'\\\1',str(dest))
edit = f'\n# Added by Tokonomi\nexport PATH="{escaped}:$PATH"\n'
dest.mkdir(parents=True,exist_ok=True)
created = []
try:
    with tempfile.TemporaryDirectory(dir=dest) as scratch:
        for path,payload,mode in [(meta,metadata,0o644),(marker,profile.name.encode() if patch else b"",0o600),(exe,binary,0o755)]:
            staged = Path(scratch) / path.name
            staged.write_bytes(payload)
            staged.chmod(mode)
            os.link(staged,path)
            created.append(path)
    if patch:
        with profile.open("a") as stream:
            stream.write(edit)
except BaseException:
    for path in reversed(created):
        path.unlink()
    raise
print(f"Installed tokonomi {label} at {exe}")
if patch:
    print(f'For this terminal run export PATH="{escaped}:$PATH"')
PY
