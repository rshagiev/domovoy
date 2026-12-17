#!/usr/bin/env python3
from __future__ import annotations

import argparse
import json
import pathlib
import subprocess
from typing import Any


PROJECT_ROOT = pathlib.Path(__file__).resolve().parents[3]
SCENES_PATH = PROJECT_ROOT / "config" / "home-scenes.json"
DEVICES_PATH = PROJECT_ROOT / "config" / "home-devices.json"


def load_devices() -> dict[str, dict[str, Any]]:
    return json.loads(DEVICES_PATH.read_text())["devices"]


def device_named(alias: str) -> dict[str, Any]:
    devices = load_devices()
    if alias not in devices:
        raise SystemExit(f"Unknown device: {alias}. Use ./bin/home devices")
    return devices[alias]


def cmd_devices(args: argparse.Namespace) -> int:
    devices = load_devices()
    external = json.loads(DEVICES_PATH.read_text()).get("external_devices", {})
    if args.room:
        devices = {key: value for key, value in devices.items() if value["room"] == args.room}
        external = {key: value for key, value in external.items() if value.get("room") == args.room}
    print(json.dumps({"registry": str(DEVICES_PATH), "live_state": False,
                      "devices": devices, "external_devices": external}, ensure_ascii=False, indent=2))
    return 0


def cmd_get(args: argparse.Namespace) -> int:
    if args.alias == "purifier":
        return cmd_purifier(argparse.Namespace(action="status", mode=None))
    if args.alias == "vacuum":
        return cmd_vacuum(argparse.Namespace(action="status"))
    device = device_named(args.alias)
    result = subprocess.run(["homeclaw-cli", "get", device["id"], "--json"],
                            capture_output=True, text=True, timeout=30)
    try:
        live = json.loads(result.stdout)
    except json.JSONDecodeError:
        print(json.dumps({"ok": False, "alias": args.alias,
                          "error": result.stderr.strip() or result.stdout.strip() or "No JSON response"},
                         ensure_ascii=False))
        return 1
    names = {"power", "brightness", "hue", "saturation", "current_position", "target_position",
             "position_state", "battery_level", "motion_detected", "contact_state", "active",
             "lock_current_state", "lock_target_state", "low_battery", "status_fault",
             "temperature", "humidity", "00000070-0000-1000-8000-0026BB765291"}
    services = []
    for service in live.get("services", []):
        if device.get("service_id") and service["id"] != device["service_id"]:
            continue
        values = [{key: char[key] for key in ("name", "value", "read", "writable") if key in char}
                  for char in service.get("characteristics", []) if char["name"] in names]
        if values:
            services.append({"id": service["id"], "name": service["name"], "characteristics": values})
    output = {key: live[key] for key in ("id", "name", "room", "refreshed", "read_attempted",
                                        "read_succeeded", "reachable") if key in live}
    output.update(alias=args.alias, services=services)
    print(json.dumps(output, ensure_ascii=False, indent=2))
    if not output.get("refreshed") or not output.get("read_succeeded") or not services:
        return 1
    return result.returncode


def cmd_set(args: argparse.Namespace) -> int:
    device = device_named(args.alias)
    if args.characteristic not in device.get("writable", []):
        raise SystemExit(f"{args.alias}: supported writes: {device.get('writable', [])}")
    command = ["homeclaw-cli", "set", device["id"], args.characteristic, args.value,
               "--service-id", device["service_id"], "--json"]
    if args.dry_run:
        command.append("--dry-run")
    code = subprocess.run(command, timeout=30).returncode
    if code or args.dry_run:
        return code
    return cmd_get(args)


def cmd_light(args: argparse.Namespace) -> int:
    args.characteristic = "power"
    args.value = "true" if args.state == "on" else "false"
    return cmd_set(args)


def load_scenes() -> dict[str, dict[str, Any]]:
    return json.loads(SCENES_PATH.read_text())


def resolve_step(step: list[str]) -> list[str]:
    if not step:
        raise ValueError("empty scene step")
    executable = step[0]
    if executable.startswith("./"):
        path = PROJECT_ROOT / executable[2:]
        if path.parent == PROJECT_ROOT and not path.exists():
            moved = PROJECT_ROOT / "bin" / path.name
            if moved.is_file():
                path = moved
        return [str(path), *step[1:]]
    return step


def run_step(args: list[str]) -> dict[str, Any]:
    resolved_args = resolve_step(args)
    result = subprocess.run(resolved_args, cwd=PROJECT_ROOT, text=True, capture_output=True)
    stdout = result.stdout.strip()
    stderr = result.stderr.strip()
    parsed: Any = None
    if stdout.startswith("{") or stdout.startswith("["):
        try:
            parsed = json.loads(stdout)
        except json.JSONDecodeError:
            parsed = None
    return {
        "command": " ".join(args),
        "returncode": result.returncode,
        "stdout": stdout,
        "stderr": stderr,
        "json": parsed,
        "ok": result.returncode == 0,
    }


def cmd_actions(_: argparse.Namespace) -> int:
    scenes = load_scenes()
    data = {
        "scenes": {
            name: {
                "description": scene.get("description", ""),
                "actions": sorted(action for action in scene if action != "description"),
            }
            for name, scene in scenes.items()
        },
        "config": str(SCENES_PATH),
    }
    print(json.dumps(data, ensure_ascii=False, indent=2))
    return 0


def cmd_scene(args: argparse.Namespace) -> int:
    scenes = load_scenes()
    scene = scenes.get(args.name)
    if not scene:
        raise SystemExit(f"Unknown scene: {args.name}. Known scenes: {', '.join(sorted(scenes))}")
    steps = scene.get(args.action)
    if not steps:
        raise SystemExit(f"Scene {args.name} does not define action {args.action}")
    results = [run_step(step) for step in steps]
    data = {
        "scene": args.name,
        "action": args.action,
        "ok": all(result["ok"] for result in results),
        "steps": results,
    }
    print(json.dumps(data, ensure_ascii=False, indent=2))
    return 0 if data["ok"] else 1


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(description="Apple Home device map, live control, scenes and HomePod speech.")
    sub = parser.add_subparsers(dest="command", required=True)

    p = sub.add_parser("aqara", help="Use authenticated Aqara Agent remote MCP.")
    p.add_argument("arguments", nargs=argparse.REMAINDER)
    p.set_defaults(func=cmd_aqara)

    p = sub.add_parser("vacuum", help="Roborock session completion and live reads through Keychain.")
    p.add_argument("action", choices=["request-code", "finish-login", "devices", "status", "start", "pause", "stop", "dock"])
    p.set_defaults(func=cmd_vacuum)

    p = sub.add_parser("purifier", help="Local Xiaomi Air Purifier 4 status/power/mode with verified readback.")
    p.add_argument("action", choices=["status", "on", "off", "mode"])
    p.add_argument("mode", nargs="?", choices=["auto", "sleep", "favorite"])
    p.set_defaults(func=cmd_purifier)

    p = sub.add_parser("xiaomi-login", help="Start a bounded Xiaomi QR login; show its localhost URL to the user.")
    p.add_argument("--ip", metavar="IP", help="Select the Air Purifier 4 with this reserved LAN address.")
    p.set_defaults(func=cmd_xiaomi_login)

    p = sub.add_parser("devices", help="Show mapped device aliases and physical descriptions; no live reads.")
    p.add_argument("--room")
    p.set_defaults(func=cmd_devices)

    p = sub.add_parser("get", help="Read a mapped device's live characteristics.")
    p.add_argument("alias")
    p.set_defaults(func=cmd_get)

    p = sub.add_parser("set", help="Set a mapped characteristic and verify through HomeClaw.")
    p.add_argument("alias")
    p.add_argument("characteristic")
    p.add_argument("value")
    p.add_argument("--dry-run", action="store_true")
    p.set_defaults(func=cmd_set)

    p = sub.add_parser("light", help="Turn a mapped light channel on/off with an optional dry run.")
    p.add_argument("alias")
    p.add_argument("state", choices=["on", "off"])
    p.add_argument("--dry-run", action="store_true")
    p.set_defaults(func=cmd_light)

    p = sub.add_parser("say", help="Speak through both HomePods with a shared AirPlay clock.")
    p.add_argument("text")
    p.add_argument("--volume", type=int)
    p.set_defaults(func=cmd_say)

    p = sub.add_parser("actions", help="List available orchestrated scenes.")
    p.set_defaults(func=cmd_actions)

    p = sub.add_parser("scene", help="Run or inspect an orchestrated home scene.")
    p.add_argument("name")
    p.add_argument("action", choices=["status", "on", "off"])
    p.set_defaults(func=cmd_scene)

    return parser


def cmd_say(args: argparse.Namespace) -> int:
    command = [str(PROJECT_ROOT / ".homekit-venv/bin/python"),
               str(pathlib.Path(__file__).with_name("home_speech.py")), args.text]
    if args.volume is not None:
        command.extend(["--volume", str(args.volume)])
    return subprocess.run(command, cwd=PROJECT_ROOT).returncode


def cmd_aqara(args: argparse.Namespace) -> int:
    return subprocess.run([str(PROJECT_ROOT / "bin" / "aqara"), "remote", *(args.arguments or ["homes"])],
                          cwd=PROJECT_ROOT).returncode


def cmd_vacuum(args: argparse.Namespace) -> int:
    return subprocess.run([str(PROJECT_ROOT / ".roborock-venv/bin/python"),
                           str(pathlib.Path(__file__).with_name("roborock_agent.py")), args.action],
                          cwd=PROJECT_ROOT).returncode


def cmd_xiaomi_login(args: argparse.Namespace) -> int:
    command = [str(PROJECT_ROOT / ".miio-venv/bin/python"),
               str(pathlib.Path(__file__).with_name("xiaomi_qr_login.py"))]
    if args.ip:
        command.extend(["--ip", args.ip])
    return subprocess.run(command, cwd=PROJECT_ROOT).returncode


def cmd_purifier(args: argparse.Namespace) -> int:
    command = [str(PROJECT_ROOT / ".miio-venv/bin/python"),
               str(pathlib.Path(__file__).with_name("purifier_agent.py")), args.action]
    if args.mode:
        command.append(args.mode)
    return subprocess.run(command, cwd=PROJECT_ROOT, timeout=60).returncode


def main() -> int:
    args = build_parser().parse_args()
    return args.func(args)


if __name__ == "__main__":
    raise SystemExit(main())
