"""Register a per-user half-hourly refresh after verifying the first snapshot."""
import plistlib
from pathlib import Path
import shutil
import subprocess
import sys
import os

home = Path.home()
label = "sh.tokonomi.widget.refresh"
plist = home / "Library/LaunchAgents" / (label + ".plist")
helper = home / "Applications/Tokonomi.app/Contents/Resources/refresh.py"
cli = shutil.which("tokonomi")
if not cli:
    sys.exit("Install tokonomi first")
command = [sys.executable, str(helper), cli]
subprocess.run(command, check=True)
plist.parent.mkdir(parents=True, exist_ok=True)
with plist.open("xb") as stream:
    plistlib.dump(dict(Label=label, ProgramArguments=command,
                       StartInterval=1800, RunAtLoad=True, Umask=63), stream)
subprocess.run(["launchctl", "bootstrap", f"gui/{os.getuid()}", str(plist)], check=True)
