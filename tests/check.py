"""Offline checks. Use disposable aliases and a fake HomeClaw executable."""
import json
from pathlib import Path
import tempfile
import re
import shutil
import subprocess
import os

root = Path(__file__).resolve().parents[1]
for doc in root.rglob("*.md"):
    if set(doc.relative_to(root).parts) & {".build",".git","target","node_modules"}:
        continue
    for href in re.findall(r'\]\(([^ )]+)\)',doc.read_text()):
        if "://" not in href:
            assert (doc.parent / href.split("#")[0]).exists(), (doc,href)

with tempfile.TemporaryDirectory() as temp:
    work = Path(temp)
    for folder in ("bin","skills","examples"):
        shutil.copytree(root / folder, work / folder)
    fake = work / "bin/homeclaw-cli"
    fake.write_text("""#!/bin/sh
case "$1" in
list) echo '[{"name":"Lamp","id":"fake"}]' ;;
get) echo '{"refreshed":true,"read_succeeded":1,"services":[{"id":"s","name":"Lamp","characteristics":[{"name":"power","value":false}]}]}' ;;
set) test "$6" = s && test "$8" = --dry-run ;;
status) echo '{}' ;;
*) exit 2 ;;
esac
""")
    fake.chmod(0o700)
    def run(*cmd, success=True):
        result = subprocess.run(cmd,cwd=work,capture_output=True,text=True,
                                env=dict(os.environ,PATH=str(work/'bin')+':'+os.environ['PATH']))
        assert (result.returncode == 0) == success, (cmd,result.stderr)
        return result.stdout
    run('./bin/setup')
    run('./bin/map-home')
    run('./bin/map-home',success=False)
    assert json.loads(run('./bin/home','get','device-1'))['read_succeeded']==1
    run('./bin/home','light','device-1','off','--dry-run',success=False)
    mapping = work / "config/home-devices.json"
    data = json.loads(mapping.read_text())
    data["devices"]["device-1"].update(service_id="s",writable=["power"])
    mapping.write_text(json.dumps(data))
    run('./bin/setup')
    run('./bin/home','light','device-1','off','--dry-run')
    fake.write_text(fake.read_text().replace('"refreshed":true','"refreshed":false'))
    run('./bin/home','get','device-1',success=False)
print("Local links, setup, alias mapping, dry run and stale-read handling passed")
