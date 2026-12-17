"""One-time Xiaomi QR login. Persist session/device token in Keychain, never stdout."""
import argparse
import importlib.util
from ipaddress import IPv4Address
import json
import logging
import pathlib
import re
import subprocess
import socket
import sys
import time
from http.server import BaseHTTPRequestHandler, HTTPServer
from threading import Thread
from urllib.parse import urlparse

ROOT = pathlib.Path(__file__).resolve().parents[3]
SOURCE = ROOT / "tools/xiaomi-cloud-tokens-extractor/token_extractor.py"


def save(account, value, service="xiaomi-cloud"):
    subprocess.run(["security", "add-generic-password", "-U", "-s", service,
                    "-a", account, "-w", value], capture_output=True, check=True)


def main():
    parser = argparse.ArgumentParser(description="Authorize a Xiaomi Air Purifier 4 on this Mac.")
    parser.add_argument("--ip", type=IPv4Address, help="LAN address of the selected purifier")
    args = parser.parse_args()
    argv = sys.argv
    sys.argv = [str(SOURCE)]
    spec = importlib.util.spec_from_file_location("xiaomi_extractor", SOURCE)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    sys.argv = argv
    logging.disable(logging.CRITICAL)
    client = module.QrCodeXiaomiCloudConnector()
    original_request = client._session.request

    def bounded_request(*args, **kwargs):
        kwargs.setdefault("timeout", 15)
        return original_request(*args, **kwargs)

    client._session.request = bounded_request
    if not client.login_step_1():
        raise RuntimeError("Xiaomi did not issue a QR login session")
    # Local DNS served a bad edge certificate for ru.lp.account.xiaomi.com.
    # Resolve just this host through Cloudflare for this process; URL, SNI and
    # certificate verification retain the original hostname. No router changes.
    auth_host = urlparse(client._long_polling_url).hostname
    answers = subprocess.check_output(["dig", "@1.1.1.1", "+short", auth_host, "A"],
                                      text=True, timeout=10).splitlines()
    addresses = []
    for address in answers:
        try:
            socket.inet_aton(address)
        except OSError:
            continue
        addresses.append(address)
    if not addresses:
        raise RuntimeError("No verified DNS address for Xiaomi login host")
    original_resolver = socket.getaddrinfo

    def resolve(host, port, *args, **kwargs):
        return original_resolver(addresses[0] if host == auth_host else host, port, *args, **kwargs)

    socket.getaddrinfo = resolve
    image = client._session.get(client._qr_image_url).content

    class Handler(BaseHTTPRequestHandler):
        def do_GET(self):
            if self.path == "/qr.png":
                body, kind = image, "image/png"
            elif self.path == "/":
                body = ('<!doctype html><meta charset="utf-8"><title>Xiaomi: вход для дома</title>'
                        '<h1>Вход Xiaomi для управления очистителем</h1>'
                        '<p>Открой сканер в Mi Home, отсканируй QR и подтверди вход.</p>'
                        '<img src="/qr.png" width="480" height="480">'
                        '<p>Ключ будет сохранён в связке ключей этого Mac. Код действует несколько минут.</p>').encode()
                kind = "text/html; charset=utf-8"
            else:
                self.send_error(404)
                return
            self.send_response(200)
            self.send_header("Content-Type", kind)
            self.send_header("Cache-Control", "no-store")
            self.end_headers()
            self.wfile.write(body)

        def log_message(self, *args):
            pass

    server = HTTPServer(("127.0.0.1", 0), Handler)
    Thread(target=server.serve_forever, daemon=True).start()
    print(json.dumps({"phase": "scan_qr", "url": f"http://127.0.0.1:{server.server_port}",
                      "auth_host": auth_host, "dns_source": "1.1.1.1"}), flush=True)
    try:
        deadline = time.monotonic() + 180
        data = None
        connection_failures = 0
        while time.monotonic() < deadline:
            try:
                response = client._session.get(client._long_polling_url, timeout=10)
            except module.requests.exceptions.Timeout:
                continue
            except module.requests.exceptions.ConnectionError:
                connection_failures += 1
                if connection_failures >= 3:
                    raise RuntimeError("Xiaomi long-poll connection repeatedly failed") from None
                continue
            if response.status_code == 200:
                candidate = client.to_json(response.text)
                if all(candidate.get(k) for k in ("userId", "ssecurity", "location")):
                    data = candidate
                    break
                raise RuntimeError("Xiaomi did not authorize the QR login")
        if data is None:
            raise TimeoutError("QR login expired; no background retry is running")
        client.userId = data["userId"]
        client._ssecurity = data["ssecurity"]
        client._location = data["location"]
        if not client.login_step_4():
            raise RuntimeError("Xiaomi did not return a service token")
        save("session", json.dumps({"userId": client.userId, "ssecurity": client._ssecurity,
                                   "serviceToken": client._serviceToken}))
        print(json.dumps({"phase": "authorized", "session_saved": True}), flush=True)
        devices, candidates = [], {}
        for region in ["ru", "de", "cn", "us", "sg", "in", "i2", "tw"]:
            homes = client.get_homes(region) or {}
            for home in homes.get("result", {}).get("homelist", []) or []:
                result = client.get_devices(region, home["id"], client.userId) or {}
                for device in result.get("result", {}).get("device_info", []) or []:
                    if device.get("model") != "xiaomi.airp.mp4":
                        continue
                    safe = {k: device.get(k) for k in ("name", "model", "localip")}
                    safe["region"] = region
                    devices.append(safe)
                    ip = safe["localip"]
                    if not ip or (args.ip is not None and ip != str(args.ip)):
                        continue
                    token = (device.get("token") or "").lower()
                    if re.fullmatch(r"[0-9a-f]{32}", token) and token not in ("0" * 32, "f" * 32):
                        candidates[(ip, token)] = safe
            if candidates and args.ip is not None:
                break
        saved = len(candidates) == 1
        if saved:
            (_, token), metadata = next(iter(candidates.items()))
            save("purifier", token, "xiaomi-miio")
            save("purifier_metadata", json.dumps(metadata), "xiaomi-miio")
        print(json.dumps({"ok": saved, "purifier_token_saved": saved, "matches": len(candidates),
                          "purifiers": devices}, ensure_ascii=False), flush=True)
        return 0 if saved else 1
    finally:
        server.shutdown()
        server.server_close()
        client._session.close()
        socket.getaddrinfo = original_resolver


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except Exception as error:
        # Exception payloads/URLs can contain session secrets; print type only.
        print(json.dumps({"ok": False, "error_type": type(error).__name__,
                          "message": "Xiaomi QR setup did not complete; credentials were not printed."}), flush=True)
        raise SystemExit(1)
