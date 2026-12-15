"""Install a public RSA-3072 PKCS#1 DER key into both clients and the release verifier."""
import base64
from pathlib import Path
import sys

root = Path(__file__).resolve().parents[2]
if len(sys.argv) != 2:
    raise SystemExit("Usage: python3 scripts/release/pin-key.py /path/to/public.der")
key = Path(sys.argv[1]).read_bytes()
if (len(key) != 398 or not key.startswith(bytes.fromhex("3082018a0282018100"))
        or not key.endswith(bytes.fromhex("0203010001"))):
    raise SystemExit("Expected RSA-3072 public DER (PKCS#1, exponent 65537)")
public = root / "scripts/release/public-key.b64"
previous = public.read_text().strip()
encoded = base64.b64encode(key).decode("ascii")
if previous not in ("UNCONFIGURED", encoded):
    raise SystemExit("A release key is already pinned. Existing installations require a key rotation plan.")
files = {path: path.read_text() for path in [root/"install.sh",root/"install.ps1"]}
if any(text.count(previous) < 1 for text in files.values()):
    raise SystemExit("Pinned key mismatch")
for path,text in files.items():
    path.write_text(text.replace(previous,encoded,1))
public.write_text(encoded+"\n")
