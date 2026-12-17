"""Install the pinned macOS arm64 AirPlay client after checksum verification."""
import hashlib
import json
from pathlib import Path
import platform
from urllib.request import urlopen

if (platform.system(), platform.machine()) != ("Darwin", "arm64"):
    raise SystemExit("Requires Apple Silicon macOS")
root = Path(__file__).resolve().parents[1] / "tools/airplay-cli"
spec = json.loads((root / "provenance.json").read_text())
with urlopen(spec["source"], timeout=90) as response:
    data = response.read()
if hashlib.sha256(data).hexdigest() != spec["sha256"]:
    raise SystemExit("AirPlay client checksum mismatch")
binary = root / "cliairplay"
with binary.open("xb") as file:
    file.write(data)
binary.chmod(0o700)
