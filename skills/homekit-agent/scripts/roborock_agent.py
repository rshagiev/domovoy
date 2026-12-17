"""Roborock authentication and live reads, with credentials exclusively in Keychain."""
import argparse
import asyncio
import getpass
import json
import logging
import subprocess
import sys
import time

import aiohttp
from roborock.data import UserData
from roborock.devices.device_manager import UserParams, create_device_manager
from roborock.web_api import RoborockApiClient
from roborock.web_api._base import IotLoginInfo

logging.disable(logging.CRITICAL)


def key(account):
    result = subprocess.run(["security", "find-generic-password", "-s", "roborock",
                             "-a", account, "-w"], capture_output=True, text=True)
    if result.returncode:
        raise RuntimeError("Missing Roborock " + account + " in Keychain")
    return result.stdout.strip()


def save(account, value):
    subprocess.run(["security", "add-generic-password", "-U", "-s", "roborock",
                    "-a", account, "-w", value], capture_output=True, check=True)


async def execute(action):
    manager = None
    async with aiohttp.ClientSession(timeout=aiohttp.ClientTimeout(total=20)) as session:
        if action in ("request-code", "finish-login"):
            client = RoborockApiClient(username=key("email"), base_url=key("base_url"), session=session)
            client._iot_login_info = IotLoginInfo(base_url=key("base_url"), country=key("country"),
                                                 country_code=key("country_code"))
            if action == "request-code":
                save("auth_device_identifier", client._device_identifier)
                await client.request_code_v4()
                save("code_requested_at", str(int(time.time())))
                return {"ok": True, "code_requested": True, "client_context_saved": True}
            client._device_identifier = key("auth_device_identifier")
            code = getpass.getpass("Roborock email code: ") if sys.stdin.isatty() else sys.stdin.readline().strip()
            if not code.isdigit() or not 4 <= len(code) <= 8:
                raise ValueError("Expected a verification code, not a password")
            user = await client.code_login_v4(code, country=key("country"), country_code=int(key("country_code")))
            save("user_data", json.dumps(user.as_dict()))
            save("username", key("email"))
            save("account_type", "email")
            return {"ok": True, "session_saved_to_keychain": True}
        params = UserParams(username=key("username"), user_data=UserData.from_dict(json.loads(key("user_data"))),
                            base_url=key("base_url"))
        manager = None
        try:
            manager = await create_device_manager(params, session=session)
            devices = await manager.get_devices()
            if action in ("start", "pause", "stop", "dock") and len(devices) != 1:
                raise RuntimeError("Movement requires exactly one robot on the account")
            output = []
            for device in devices:
                item = {"name": device.name, "model": device.product.model}
                if action != "devices":
                    if not device.v1_properties:
                        item["error"] = "Device has no V1 status trait"
                    else:
                        command = {"start": "app_start", "pause": "app_pause", "stop": "app_stop",
                                   "dock": "app_charge"}.get(action)
                        if command:
                            ack = await asyncio.wait_for(device.v1_properties.command.send(command), 15)
                            item.update(command_sent=command, acknowledgment=ack)
                            await asyncio.sleep(1)
                        status = device.v1_properties.status
                        await asyncio.wait_for(status.refresh(), 15)
                        item.update({"local_connection": device.is_local_connected,
                                     "state": getattr(status.state, "name", status.state),
                                     "battery": status.battery,
                                     "error": getattr(status.error_code, "name", status.error_code)})
                output.append(item)
            return {"ok": True, "devices": output}
        finally:
            if manager:
                await manager.close()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=["request-code", "finish-login", "devices", "status", "start", "pause", "stop", "dock"])
    args = parser.parse_args()
    try:
        result = asyncio.run(asyncio.wait_for(execute(args.action), 70))
        print(json.dumps(result, ensure_ascii=False, indent=2))
    except Exception as error:
        # Keep request URLs, email codes and user-data objects out of logs.
        print(json.dumps({"ok": False, "error_type": type(error).__name__,
                          "message": "Roborock request failed; no credentials were printed."}))
        raise SystemExit(1)
