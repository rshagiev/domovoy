#!/usr/bin/env python3
from __future__ import annotations

import argparse
import json
import pathlib
import re
import subprocess
import sys


PROJECT_ROOT = pathlib.Path(__file__).resolve().parents[3]
PYTHON = PROJECT_ROOT / ".homekit-venv" / "bin" / "python"
ATVREMOTE = PROJECT_ROOT / ".homekit-venv" / "bin" / "atvremote"
KEYCHAIN_SERVICE = "domovoy-apple-tv"
DEFAULT_IDENTIFIER = ""
DEFAULT_ADDRESS = ""
APP_ALIASES = {
    "youtube": "com.google.ios.youtube",
    "vlc": "org.videolan.vlc-ios",
    "kinopoisk": "ru.kinopoisk",
    "vk-video": "com.vk.vkvideo.tvos",
    "tv": "com.apple.TVWatchList",
    "settings": "com.apple.TVSettings",
}
REMOTE_COMMANDS = [
    "home",
    "menu",
    "select",
    "up",
    "down",
    "left",
    "right",
    "play_pause",
    "stop",
    "screensaver",
    "control_center",
    "volume_up",
    "volume_down",
]


def run(args: list[str], *, check: bool = False, capture: bool = True) -> subprocess.CompletedProcess[str]:
    return subprocess.run(args, cwd=PROJECT_ROOT, check=check, text=True, capture_output=capture)


def keychain_get(account: str) -> str | None:
    result = run(["security", "find-generic-password", "-s", KEYCHAIN_SERVICE, "-a", account, "-w"])
    if result.returncode != 0:
        return None
    return result.stdout.rstrip("\n")


def require_tools() -> None:
    if not PYTHON.exists() or not ATVREMOTE.exists():
        raise SystemExit("pyatv is not installed. Run: .homekit-venv/bin/python -m pip install pyatv")


def atv_base_args() -> list[str]:
    require_tools()
    identifier = keychain_get("identifier") or DEFAULT_IDENTIFIER
    credentials = keychain_get("companion_credentials")
    if not credentials:
        raise SystemExit("Missing Apple TV Companion credentials in Keychain service domovoy-apple-tv")
    return [
        str(ATVREMOTE),
        "--storage",
        "none",
        "--id",
        identifier,
        "--protocol",
        "companion",
        "--companion-credentials",
        credentials,
    ]


def atv_protocol_args(protocol: str) -> list[str]:
    require_tools()
    identifier = keychain_get("identifier") or DEFAULT_IDENTIFIER
    args = [str(ATVREMOTE), "--storage", "none", "--id", identifier, "--protocol", protocol]
    if protocol == "companion":
        credentials = keychain_get("companion_credentials")
        if not credentials:
            raise SystemExit("Missing Apple TV Companion credentials in Keychain service domovoy-apple-tv")
        return args + ["--companion-credentials", credentials]
    if protocol == "airplay":
        credentials = keychain_get("airplay_credentials")
        if not credentials:
            raise SystemExit("Missing Apple TV AirPlay credentials in Keychain service domovoy-apple-tv")
        return args + ["--airplay-credentials", credentials]
    if protocol == "raop":
        credentials = keychain_get("raop_credentials")
        if not credentials:
            raise SystemExit("Missing Apple TV RAOP credentials in Keychain service domovoy-apple-tv")
        return args + ["--raop-credentials", credentials]
    raise ValueError(f"unsupported protocol: {protocol}")


def atv_command(command: str) -> subprocess.CompletedProcess[str]:
    return run(atv_base_args() + [command])


def atv_command_args(args: list[str]) -> subprocess.CompletedProcess[str]:
    return run(atv_base_args() + args)


def clean_output(text: str) -> str:
    lines = []
    for line in text.splitlines():
        if "NotOpenSSLWarning" in line or "warnings.warn" in line:
            continue
        lines.append(line)
    return "\n".join(lines).strip()


def cmd_check(_: argparse.Namespace) -> int:
    data = {
        "service": KEYCHAIN_SERVICE,
        "identifier": keychain_get("identifier") or DEFAULT_IDENTIFIER,
        "address": keychain_get("address") or DEFAULT_ADDRESS,
        "name": keychain_get("name"),
        "has_companion_credentials": keychain_get("companion_credentials") is not None,
        "has_airplay_credentials": keychain_get("airplay_credentials") is not None,
        "has_raop_credentials": keychain_get("raop_credentials") is not None,
        "atvremote": str(ATVREMOTE) if ATVREMOTE.exists() else None,
    }
    print(json.dumps(data, ensure_ascii=False, indent=2))
    return 0


def cmd_scan(_: argparse.Namespace) -> int:
    require_tools()
    result = run([str(ATVREMOTE), "-t", "5", "scan"])
    output = clean_output((result.stdout or "") + (result.stderr or ""))
    print(output)
    return result.returncode


def cmd_status(_: argparse.Namespace) -> int:
    result = atv_command("power_state")
    output = clean_output((result.stdout or "") + (result.stderr or ""))
    state = output.splitlines()[-1] if output else ""
    print(json.dumps({"power_state": state}, ensure_ascii=False, indent=2))
    return result.returncode


def cmd_features(_: argparse.Namespace) -> int:
    result = atv_command("features")
    output = clean_output((result.stdout or "") + (result.stderr or ""))
    features: dict[str, str] = {}
    for line in output.splitlines():
        if line.startswith("Legend:"):
            break
        match = re.match(r"^([A-Za-z0-9]+):\s+([A-Za-z]+)", line.strip())
        if match:
            features[match.group(1)] = match.group(2)
    print(json.dumps({"features": features}, ensure_ascii=False, indent=2))
    return result.returncode


def parse_app_list(output: str) -> list[dict[str, str]]:
    apps: list[dict[str, str]] = []
    for name, bundle_id in re.findall(r"App: (.*?) \((.*?)\)", output):
        apps.append({"name": name, "bundle_id": bundle_id})
    return apps


def cmd_apps(_: argparse.Namespace) -> int:
    result = atv_command("app_list")
    output = clean_output((result.stdout or "") + (result.stderr or ""))
    print(json.dumps({"apps": parse_app_list(output)}, ensure_ascii=False, indent=2))
    return result.returncode


def cmd_playing(_: argparse.Namespace) -> int:
    result = atv_command("playing")
    output = clean_output((result.stdout or "") + (result.stderr or ""))
    data: dict[str, str] = {}
    for line in output.splitlines():
        if ":" in line:
            key, value = line.split(":", 1)
            data[key.strip().lower().replace(" ", "_")] = value.strip()
    print(json.dumps({"playing": data, "raw": output}, ensure_ascii=False, indent=2))
    return result.returncode


def cmd_device_info(_: argparse.Namespace) -> int:
    result = atv_command("device_info")
    output = clean_output((result.stdout or "") + (result.stderr or ""))
    data: dict[str, str] = {}
    for line in output.splitlines():
        if ":" in line:
            key, value = line.split(":", 1)
            data[key.strip().lower().replace("/", "_").replace(" ", "_")] = value.strip()
    print(json.dumps({"device_info": data, "raw": output}, ensure_ascii=False, indent=2))
    return result.returncode


def cmd_accounts(_: argparse.Namespace) -> int:
    result = atv_command("account_list")
    output = clean_output((result.stdout or "") + (result.stderr or ""))
    accounts = []
    for name, account_id in re.findall(r"Account: (.*?) \((.*?)\)", output):
        accounts.append({"name": name, "account_id": account_id})
    print(json.dumps({"accounts": accounts, "raw": output}, ensure_ascii=False, indent=2))
    return result.returncode


def cmd_launch(args: argparse.Namespace) -> int:
    bundle_id = APP_ALIASES.get(args.bundle_id, args.bundle_id)
    result = atv_command_args([f"launch_app={bundle_id}"])
    output = clean_output((result.stdout or "") + (result.stderr or ""))
    print(json.dumps({"requested": args.bundle_id, "bundle_id": bundle_id, "output": output, "ok": result.returncode == 0}, ensure_ascii=False, indent=2))
    return result.returncode


def cmd_open(args: argparse.Namespace) -> int:
    bundle_id = APP_ALIASES.get(args.app, args.app)
    power = atv_command("turn_on")
    launch = atv_command_args([f"launch_app={bundle_id}"])
    status = atv_command("power_state")
    power_state = clean_output((status.stdout or "") + (status.stderr or "")).splitlines()[-1]
    data = {
        "requested": args.app,
        "bundle_id": bundle_id,
        "power_output": clean_output((power.stdout or "") + (power.stderr or "")),
        "launch_output": clean_output((launch.stdout or "") + (launch.stderr or "")),
        "power_state": power_state,
        "ok": power.returncode == 0 and launch.returncode == 0 and power_state == "PowerState.On",
    }
    print(json.dumps(data, ensure_ascii=False, indent=2))
    return 0 if data["ok"] else 1


def cmd_remote(args: argparse.Namespace) -> int:
    result = atv_command(args.button)
    output = clean_output((result.stdout or "") + (result.stderr or ""))
    print(json.dumps({"button": args.button, "output": output, "ok": result.returncode == 0}, ensure_ascii=False, indent=2))
    return result.returncode


def cmd_stream_audio(args: argparse.Namespace) -> int:
    path = pathlib.Path(args.path)
    if not path.is_absolute():
        path = PROJECT_ROOT / path
    result = run(atv_protocol_args("raop") + [f"stream_file={path}"])
    output = clean_output((result.stdout or "") + (result.stderr or ""))
    print(json.dumps({"path": str(path), "output": output, "ok": result.returncode == 0}, ensure_ascii=False, indent=2))
    return result.returncode


def cmd_play_url(args: argparse.Namespace) -> int:
    result = run(atv_protocol_args("airplay") + [f"play_url={args.url}"])
    output = clean_output((result.stdout or "") + (result.stderr or ""))
    print(json.dumps({"url": args.url, "output": output, "ok": result.returncode == 0}, ensure_ascii=False, indent=2))
    return result.returncode


def cmd_actions(_: argparse.Namespace) -> int:
    data = {
        "safe_read": [
            "./bin/appletv check",
            "./bin/appletv status",
            "./bin/appletv features",
            "./bin/appletv apps",
            "./bin/appletv playing",
            "./bin/appletv device-info",
            "./bin/appletv accounts",
        ],
        "controls": [
            "./bin/appletv power on",
            "./bin/appletv power off",
            "./bin/appletv launch <bundle_id>",
            "./bin/appletv open <alias-or-bundle-id>",
            "./bin/appletv remote <button>",
            "./bin/appletv stream-audio <wav|mp3|flac|ogg>",
            "./bin/appletv play-url <url>  # experimental video AirPlay path",
        ],
        "credentials": {
            "companion": keychain_get("companion_credentials") is not None,
            "airplay": keychain_get("airplay_credentials") is not None,
            "raop": keychain_get("raop_credentials") is not None,
        },
        "app_aliases": APP_ALIASES,
        "remote_buttons": REMOTE_COMMANDS,
    }
    print(json.dumps(data, ensure_ascii=False, indent=2))
    return 0


def cmd_power(args: argparse.Namespace) -> int:
    command = "turn_on" if args.action == "on" else "turn_off"
    control = atv_command(command)
    status = atv_command("power_state")
    control_output = clean_output((control.stdout or "") + (control.stderr or ""))
    status_output = clean_output((status.stdout or "") + (status.stderr or ""))
    state = status_output.splitlines()[-1] if status_output else ""
    expected = "PowerState.On" if args.action == "on" else "PowerState.Off"
    result = {
        "device": "AppleTV-Zal",
        "requested": args.action,
        "control_output": control_output,
        "power_state": state,
        "verified": state == expected,
    }
    print(json.dumps(result, ensure_ascii=False, indent=2))
    return 0 if result["verified"] else 1


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(description="Agent CLI for Apple TV in living room.")
    sub = parser.add_subparsers(dest="command", required=True)

    p = sub.add_parser("check", help="Show Apple TV control capability.")
    p.set_defaults(func=cmd_check)

    p = sub.add_parser("scan", help="Scan Apple TV/HomePod AirPlay devices.")
    p.set_defaults(func=cmd_scan)

    p = sub.add_parser("status", help="Read Apple TV power state.")
    p.set_defaults(func=cmd_status)

    p = sub.add_parser("features", help="Read supported Apple TV pyatv features.")
    p.set_defaults(func=cmd_features)

    p = sub.add_parser("apps", help="List launchable Apple TV apps.")
    p.set_defaults(func=cmd_apps)

    p = sub.add_parser("playing", help="Read current Apple TV playback metadata.")
    p.set_defaults(func=cmd_playing)

    p = sub.add_parser("device-info", help="Read Apple TV model/software info.")
    p.set_defaults(func=cmd_device_info)

    p = sub.add_parser("accounts", help="List Apple TV user accounts visible to pyatv.")
    p.set_defaults(func=cmd_accounts)

    p = sub.add_parser("launch", help="Launch an Apple TV app by bundle id.")
    p.add_argument("bundle_id")
    p.set_defaults(func=cmd_launch)

    p = sub.add_parser("open", help="Turn Apple TV on and launch an app alias or bundle id.")
    p.add_argument("app")
    p.set_defaults(func=cmd_open)

    p = sub.add_parser("remote", help="Send one safe remote-control button.")
    p.add_argument("button", choices=REMOTE_COMMANDS)
    p.set_defaults(func=cmd_remote)

    p = sub.add_parser("stream-audio", help="Stream an audio file to Apple TV via RAOP.")
    p.add_argument("path")
    p.set_defaults(func=cmd_stream_audio)

    p = sub.add_parser("play-url", help="Experimental AirPlay video URL playback.")
    p.add_argument("url")
    p.set_defaults(func=cmd_play_url)

    p = sub.add_parser("actions", help="Show supported Apple TV agent commands.")
    p.set_defaults(func=cmd_actions)

    p = sub.add_parser("power", help="Turn Apple TV on or off.")
    p.add_argument("action", choices=["on", "off"])
    p.set_defaults(func=cmd_power)

    return parser


def main() -> int:
    args = build_parser().parse_args()
    return args.func(args)


if __name__ == "__main__":
    raise SystemExit(main())
