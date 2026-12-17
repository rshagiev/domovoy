"""Local Xiaomi Air Purifier 4 MIoT control; token is read from Keychain."""
import argparse
import json
import logging
import subprocess
import time

from miio import Device

logging.disable(logging.CRITICAL)
MODES = {"auto": 0, "sleep": 3, "favorite": 5}
PROPERTIES = {"power": (2, 1), "fault": (2, 2), "mode": (2, 4), "fan_level_raw": (2, 5),
              "humidity_percent": (3, 1), "temperature_c": (3, 2), "air_quality_raw": (3, 3),
              "pm25_ug_m3": (3, 4), "filter_percent": (4, 1), "filter_hours_left": (4, 3)}


def key(account):
    result = subprocess.run(["security", "find-generic-password", "-s", "xiaomi-miio", "-a", account, "-w"],
                            capture_output=True, text=True, check=True)
    return result.stdout.strip()


def read(device):
    entries = list(PROPERTIES.items())
    output = {}
    for offset in range(0, len(entries), 5):
        chunk = entries[offset:offset + 5]
        rows = device.send("get_properties", [{"did": name, "siid": ids[0], "piid": ids[1]}
                                               for name, ids in chunk])
        for row in rows:
            if row.get("code") != 0 or "value" not in row:
                raise RuntimeError("MIoT property read failed")
            output[row["did"]] = row["value"]
    if set(output) != set(PROPERTIES):
        raise RuntimeError("MIoT response omitted requested properties")
    output["mode"] = next((name for name, value in MODES.items() if value == output["mode"]), output["mode"])
    return output


def main(args):
    metadata = json.loads(key("purifier_metadata"))
    device = Device(metadata["localip"], key("purifier"))
    info = device.info()
    if info.model != "xiaomi.airp.mp4":
        raise RuntimeError("Mapped IP is not the verified Air Purifier 4 model")
    before = read(device)
    result = {"ok": True, "model": info.model, "ip": metadata["localip"], "transport": "local-miio"}
    if args.action != "status":
        name, value = ("mode", MODES[args.mode]) if args.action == "mode" else ("power", args.action == "on")
        service, prop = PROPERTIES[name]
        response = device.send("set_properties", [{"did": name, "siid": service, "piid": prop, "value": value}])
        if not response or any(row.get("code") != 0 for row in response):
            raise RuntimeError("MIoT property write rejected")
        after = read(device)
        expected = args.mode if name == "mode" else value
        result.update(action=args.action, changed=before[name] != after[name], verified=after[name] == expected)
        if not result["verified"]:
            result["ok"] = False
        result["status"] = after
    else:
        result["status"] = before
    return result


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=["status", "on", "off", "mode"])
    parser.add_argument("mode", nargs="?", choices=list(MODES))
    args = parser.parse_args()
    if args.action == "mode" and args.mode is None:
        parser.error("mode requires auto, sleep or favorite")
    try:
        result = main(args)
        print(json.dumps(result, ensure_ascii=False, indent=2))
        raise SystemExit(0 if result["ok"] else 1)
    except Exception as error:
        print(json.dumps({"ok": False, "error_type": type(error).__name__,
                          "message": "Purifier request failed; token was not printed."}))
        raise SystemExit(1)
