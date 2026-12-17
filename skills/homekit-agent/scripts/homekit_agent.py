#!/usr/bin/env python3
from __future__ import annotations

import argparse
import json
import os
import pathlib
import re
import shutil
import subprocess
import sys
import urllib.error
import urllib.parse
import urllib.request
from typing import Any


PROJECT_ROOT = pathlib.Path(__file__).resolve().parents[3]
VENV = PROJECT_ROOT / ".homekit-venv"
SHORTCUTS = shutil.which("shortcuts") or "/usr/bin/shortcuts"
ITSYHOME_BASE_URL = os.environ.get("ITSYHOME_BASE_URL", "http://localhost:8423")

DESK_LAMP_SHORTCUTS = {
    "on": [
        "Настольная лампа On",
        "Настольная Лампа On",
        "Включить настольную лампу",
        "Включи настольную лампу",
        "Desk Lamp On",
    ],
    "off": [
        "Настольная лампа Off",
        "Настольная Лампа Off",
        "Выключить настольную лампу",
        "Выключи настольную лампу",
        "Desk Lamp Off",
    ],
    "toggle": [
        "Настольная лампа",
        "Настольная Лампа",
        "Переключить настольную лампу",
        "Desk Lamp",
        "Desk Lamp Toggle",
    ],
}

DESK_LAMP_TARGETS = [
    ("Зал", "Настольная Лампа"),
    ("Зал", "Настольная лампа"),
    ("Zal", "Desk Lamp"),
]


def run(args: list[str], *, check: bool = False, capture: bool = True) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        args,
        cwd=PROJECT_ROOT,
        check=check,
        text=True,
        capture_output=capture,
    )


def print_result(result: subprocess.CompletedProcess[str]) -> int:
    if result.stdout:
        print(result.stdout, end="")
    if result.stderr:
        print(result.stderr, end="", file=sys.stderr)
    return result.returncode


def ensure_venv() -> pathlib.Path:
    python = VENV / "bin" / "python"
    if not python.exists():
        run([sys.executable, "-m", "venv", str(VENV)], check=True)
        run([str(python), "-m", "pip", "install", "-q", "--upgrade", "pip"], check=True)
        run([str(python), "-m", "pip", "install", "-q", "homekit[IP]", "zeroconf"], check=True)
    return python


def shortcut_names() -> list[str]:
    if not pathlib.Path(SHORTCUTS).exists():
        return []
    result = run([SHORTCUTS, "list"])
    if result.returncode != 0:
        return []
    return [line.strip() for line in result.stdout.splitlines() if line.strip()]


def cmd_check(_: argparse.Namespace) -> int:
    home_app = pathlib.Path("/System/Applications/Home.app")
    data = {
        "shortcuts_cli": SHORTCUTS if pathlib.Path(SHORTCUTS).exists() else None,
        "home_app": str(home_app) if home_app.exists() else None,
        "homekit_venv": str(VENV) if VENV.exists() else None,
        "known_shortcuts": shortcut_names(),
    }
    print(json.dumps(data, ensure_ascii=False, indent=2))
    return 0


def cmd_shortcuts(_: argparse.Namespace) -> int:
    return print_result(run([SHORTCUTS, "list"]))


def cmd_run_shortcut(args: argparse.Namespace) -> int:
    return print_result(run([SHORTCUTS, "run", args.name], capture=True))


def run_shortcut_candidates(candidates: list[str]) -> int | None:
    available = shortcut_names()
    for name in candidates:
        if name in available:
            print(f"Running shortcut: {name}", file=sys.stderr)
            return print_result(run([SHORTCUTS, "run", name]))
    return None


def quote_path_part(value: str) -> str:
    return urllib.parse.quote(value, safe="")


def try_itsyhome(action: str, room: str, device: str) -> tuple[bool, str]:
    url = (
        f"{ITSYHOME_BASE_URL.rstrip('/')}/"
        f"{quote_path_part(action)}/{quote_path_part(room)}/{quote_path_part(device)}"
    )
    try:
        with urllib.request.urlopen(url, timeout=3) as response:
            body = response.read().decode("utf-8", errors="replace")
            return 200 <= response.status < 300, f"{url}\n{body}"
    except urllib.error.URLError as exc:
        return False, f"{url}\n{exc}"


def cmd_desk_lamp(args: argparse.Namespace) -> int:
    shortcut_result = run_shortcut_candidates(DESK_LAMP_SHORTCUTS[args.action])
    if shortcut_result is not None:
        return shortcut_result

    errors: list[str] = []
    for room, device in DESK_LAMP_TARGETS:
        ok, detail = try_itsyhome(args.action, room, device)
        if ok:
            print(detail)
            return 0
        errors.append(detail)

    print("No non-UI control backend is available for the desk lamp yet.", file=sys.stderr)
    print("Tried Shortcut candidates:", file=sys.stderr)
    for name in DESK_LAMP_SHORTCUTS[args.action]:
        print(f"- {name}", file=sys.stderr)
    print(f"Tried Itsyhome webhook base URL: {ITSYHOME_BASE_URL}", file=sys.stderr)
    for detail in errors:
        print(f"- {detail.splitlines()[0]}", file=sys.stderr)
    print(
        "Add a matching Apple Shortcut, or install/enable Itsyhome Webhooks/CLI, "
        "or pair a real HomeKit controller before using this command.",
        file=sys.stderr,
    )
    return 2


def parse_discovery(output: str) -> list[dict[str, Any]]:
    devices: list[dict[str, Any]] = []
    current: dict[str, Any] = {}
    key_map = {
        "Name": "name",
        "Url": "url",
        "Configuration number (c#)": "configuration_number",
        "Feature Flags (ff)": "feature_flags",
        "Device ID (id)": "device_id",
        "Model Name (md)": "model",
        "Protocol Version (pv)": "protocol_version",
        "State Number (s#)": "state_number",
        "Status Flags (sf)": "status_flags",
        "Category Identifier (ci)": "category",
    }
    for line in output.splitlines():
        if not line.strip():
            if current:
                devices.append(current)
                current = {}
            continue
        match = re.match(r"^([^:]+(?:\([^)]*\))?):\s*(.*)$", line)
        if not match:
            continue
        key, value = match.groups()
        mapped = key_map.get(key.strip())
        if mapped:
            current[mapped] = value.strip()
            if mapped == "url":
                ip_match = re.search(r"//\[?([0-9a-fA-F:.]+)\]?:(\d+)", value)
                if ip_match:
                    current["host"] = ip_match.group(1)
                    current["port"] = int(ip_match.group(2))
    if current:
        devices.append(current)
    return devices


def cmd_discover(args: argparse.Namespace) -> int:
    python = ensure_venv()
    result = run([str(python), "-m", "homekit.discover", "-t", str(args.timeout)])
    output = (result.stdout or "") + (result.stderr or "")
    if args.json:
        print(json.dumps(parse_discovery(output), ensure_ascii=False, indent=2))
    else:
        print(output, end="")
    return result.returncode


def cmd_ambient_on(_: argparse.Namespace) -> int:
    candidates = [
        "Ambient",
        "Включить Ambient",
        "Включи Ambient",
        "Ambient On",
        "Настольная лампа",
        "Включить настольную лампу",
        "Desk Lamp On",
    ]
    available = shortcut_names()
    for name in candidates:
        if name in available:
            print(f"Running shortcut: {name}", file=sys.stderr)
            return print_result(run([SHORTCUTS, "run", name]))
    print("No matching Shortcut found for Ambient or desk lamp.", file=sys.stderr)
    print("Known Shortcuts:", file=sys.stderr)
    for name in available:
        print(f"- {name}", file=sys.stderr)
    return 2


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(description="Agent CLI for Apple Home/HomeKit work.")
    sub = parser.add_subparsers(dest="command", required=True)

    p = sub.add_parser("check", help="Show local HomeKit/Shortcuts capability state as JSON.")
    p.set_defaults(func=cmd_check)

    p = sub.add_parser("shortcuts", help="List local Apple Shortcuts.")
    p.set_defaults(func=cmd_shortcuts)

    p = sub.add_parser("run-shortcut", help="Run a named Apple Shortcut.")
    p.add_argument("name")
    p.set_defaults(func=cmd_run_shortcut)

    p = sub.add_parser("discover", help="Read-only HomeKit/HAP IP discovery.")
    p.add_argument("--timeout", type=int, default=8)
    p.add_argument("--json", action="store_true")
    p.set_defaults(func=cmd_discover)

    p = sub.add_parser("ambient-on", help="Try to run an existing Ambient/desk-lamp Shortcut.")
    p.set_defaults(func=cmd_ambient_on)

    p = sub.add_parser("desk-lamp", help="Control the desk lamp through non-UI backends.")
    p.add_argument("action", choices=["on", "off", "toggle"])
    p.set_defaults(func=cmd_desk_lamp)

    return parser


def main() -> int:
    parser = build_parser()
    args = parser.parse_args()
    return args.func(args)


if __name__ == "__main__":
    raise SystemExit(main())
