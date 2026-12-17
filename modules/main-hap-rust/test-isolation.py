"""Encrypted loopback test. Pass a native kn1012-home binary, with aiohomekit installed."""
import asyncio
import json
from pathlib import Path
import socket
import subprocess
import sys
import tempfile
from uuid import uuid4

from aiohomekit.characteristic_cache import CharacteristicCacheMemory
from aiohomekit.controller.ip.controller import IpController
from aiohomekit.controller.ip.pairing import IpPairing
from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey


def keys():
    key = Ed25519PrivateKey.generate()
    return key.private_bytes_raw().hex(), key.public_key().public_bytes_raw().hex()


def profiles(folder, port):
    seed, public = keys()
    clients, permissions = {}, {}
    profiles = []
    for permission in (1, 0):
        name = str(uuid4())
        secret, clients[name] = keys()
        permissions[name] = permission
        profiles.append(dict(
            AccessoryPairingID="02:00:00:00:91:12", AccessoryLTPK=public,
            iOSPairingId=name, iOSDeviceLTSK=secret, iOSDeviceLTPK=clients[name],
            AccessoryIP="127.0.0.1", AccessoryIPs=["127.0.0.1"], AccessoryPort=port, Connection="IP",
        ))
    identity = dict(signSk=seed + public, signPk=public, configVersion=1, setupID="PLT1",
                    pairedClients=clients, pairedClientsPermission=permissions)
    (folder / "identity").write_text(json.dumps(identity))
    return profiles


def fixture(folder):
    devices = []
    for aid, kinds in [(1, "3E A2"), (2, "3E BC B7 49 49 49 49 49 49"),
                       (3, "3E BB 8D BA 8A 82"), (5, "3E 49")]:
        services = []
        for iid, kind in enumerate(kinds.split(), 1):
            fields = []
            if kind in ("BC", "BB"):
                fields.append(dict(iid=20, type="B0", format="uint8", value=0, perms=["pr", "pw"]))
            services.append(dict(iid=iid, type=kind, characteristics=fields))
        devices.append(dict(aid=aid, services=services))
    names = ["sleep", "display", "health", "clean", "eco", "comfwind"]
    layout = dict(username="02:00:00:00:91:12", configuration=1, graph_sha1="0" * 40, port=52163,
                  roles={2: "aircon", 3: "purifier", 5: "exit"}, accessories=devices,
                  subtypes={f"2.{i}": name for i, name in enumerate(names, 4)})
    (folder / "layout").write_text(json.dumps(layout))
    for name, body in {
        "aircon": """touch pending
while [ ! -f release ]; do sleep 0.02; done
echo '{"ok":true,"state":{"power":1}}'""",
        "purifier": """echo '{"ok":true,"status":{"power":true}}'""",
    }.items():
        script = folder / name
        script.write_text("#!/bin/sh\nset -eu\ncd \"$(dirname \"$0\")\"\n" + body + "\n")
        script.chmod(0o700)


async def check(folder, profiles):
    controller = IpController(CharacteristicCacheMemory(), None)
    a, b = [IpPairing(controller, profile) for profile in profiles]
    slow = None
    try:
        async with asyncio.timeout(5):
            while not (folder / "pending").exists():
                await asyncio.sleep(0.02)
            for client in (a, b):
                await client.list_accessories_and_characteristics()
        slow = asyncio.create_task(a.get_characteristics([(2, 20)]))
        await asyncio.sleep(0.25)
        async with asyncio.timeout(2):
            data = await b.get_characteristics([(3, 20)])
            assert data[(3, 20)]["value"] == 1
            assert not await b.put_characteristics([(3, 20, 1)])
        assert not slow.done()
        (folder / "release").touch()
        assert (await asyncio.wait_for(slow, 3))[(2, 20)]["value"] == 1
        print("PASS: second HAP controller read and wrote the purifier while the AC was waiting")
    finally:
        (folder / "release").touch()
        if slow:
            await asyncio.gather(slow, return_exceptions=True)
        await asyncio.gather(a.close(), b.close())


def main():
    with tempfile.TemporaryDirectory() as work:
        folder = Path(work)
        with socket.socket() as sock:
            sock.bind(("127.0.0.1", 0))
            port = sock.getsockname()[1]
        credentials = profiles(folder, port)
        fixture(folder)
        with subprocess.Popen([sys.argv[1], "fixture", folder / "layout", folder / "identity",
                               str(port), folder]) as process:
            try:
                asyncio.run(check(folder, credentials))
            finally:
                process.terminate()


if __name__ == "__main__":
    main()
