"""Refresh once, then keep a single per-user launch agent up to date."""
import os
from pathlib import Path
import plistlib
import shutil
import subprocess
import sys
import tempfile

home = Path.home()
label = "sh.tokonomi.widget.refresh"
plist = home / "Library/LaunchAgents" / (label + ".plist")
resources = Path(__file__).resolve().parent
if resources.name != "Resources":
    resources = home / "Applications/Tokonomi.app/Contents/Resources"
helper = resources / "refresh.py"
cli = shutil.which(sys.argv[1] if len(sys.argv) > 1 else "tokonomi")
if not cli:
    sys.exit("Install tokonomi first")
preferences = home / ".local/share/tokonomi-widget/preferences"
preferences.mkdir(mode=0o700, parents=True, exist_ok=True)
command = [sys.executable, str(helper), cli]
subprocess.run(command, check=True)
job = dict(Label=label, ProgramArguments=command + ["--scheduled"], StartInterval=300,
           WatchPaths=[str(preferences)], RunAtLoad=True, Umask=63)
domain = f"gui/{os.getuid()}"
service = f"{domain}/{label}"
loaded = subprocess.run(["launchctl", "print", service], capture_output=True).returncode == 0
plist.parent.mkdir(parents=True, exist_ok=True)
if not plist.exists() or plistlib.loads(plist.read_bytes()) != job:
    with tempfile.NamedTemporaryFile(dir=plist.parent, delete=False) as stream:
        plistlib.dump(job, stream)
    Path(stream.name).replace(plist)
    if loaded:
        subprocess.run(["launchctl", "bootout", service], check=True)
        loaded = False
if not loaded:
    subprocess.run(["launchctl", "bootstrap", domain, str(plist)], check=True)
