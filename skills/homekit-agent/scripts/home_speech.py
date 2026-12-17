"""Local speech to both HomePods, using a shared PTP clock and start time."""
from __future__ import annotations

import asyncio
import fcntl
import json
import os
import pathlib
import re
import socket
import subprocess
import tempfile
import time

ROOT = pathlib.Path(__file__).resolve().parents[3]
BIN = ROOT / "tools/airplay-cli/cliairplay"


async def speak(text: str, volume: int | None = None) -> dict:
    import pyatv
    from pyatv.const import Protocol

    config = json.loads((ROOT / "config/home-voice.json").read_text())
    hosts = config["hosts"]
    volume = config["volume"] if volume is None else volume
    if not 1 <= volume <= 100:
        raise ValueError("Volume must be 1..100")
    if not text.strip() or len(text) > 4000:
        raise ValueError("Speech must contain 1..4000 characters")
    # No overlapping sessions or competing PTP daemons from this helper.
    lock_path = pathlib.Path.home() / "Library/Caches/home-agent-speech.lock"
    lock_path.parent.mkdir(parents=True, exist_ok=True)
    with lock_path.open("a") as lock:
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            raise RuntimeError("Another home speech session is active")
        return await _session(text, volume, config, hosts, pyatv, Protocol)


async def _session(text, volume, config, hosts, pyatv, Protocol):
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as sock:
        sock.connect((hosts[0], 7000))
        local_ip = sock.getsockname()[0]
    processes, tasks, pipes = [], [], []
    states, tail = {}, []

    async def monitor(process, label):
        while line := await process.stdout.readline():
            line = line.decode(errors="replace").strip()
            # Keep operational status only; never persist RTSP/pairing dumps.
            if "[STATUS]" in line:
                tail.append(label + " " + line)
                del tail[:-24]
            state = states[label]
            if "daemon up:" in line:
                state["daemon_ready"] = True
            if "[STATUS] audio " in line:
                state["audio"] = True
            if "[STATUS] clock_ready " in line:
                state["clock_ready"] = "state=ready" in line
            if "[STATUS] started " in line:
                match = re.search(r"at_unix_ms=(\d+)", line)
                if match:
                    state["start_ms"] = int(match[1])

    async def spawn(arguments, label, stdin=None):
        states[label] = {}
        process = await asyncio.create_subprocess_exec(
            str(BIN), *arguments, stdin=stdin, stdout=asyncio.subprocess.PIPE,
            stderr=asyncio.subprocess.STDOUT,
        )
        processes.append(process)
        tasks.append(asyncio.create_task(monitor(process, label)))
        return process

    async def wait_for(predicate, timeout):
        deadline = time.monotonic() + timeout
        while not predicate():
            if any(p.returncode is not None for p in processes):
                raise RuntimeError("AirPlay process exited early: " + "\n".join(tail))
            if time.monotonic() >= deadline:
                raise TimeoutError("AirPlay readiness timeout: " + "\n".join(tail))
            await asyncio.sleep(0.05)

    try:
        with tempfile.TemporaryDirectory(prefix="home-speech-") as directory:
            directory = pathlib.Path(directory)
            subprocess.run(
                ["say", "-v", config["voice"], "-o", str(directory / "speech.aiff")],
                input=text, text=True, capture_output=True, check=True, timeout=60,
            )
            subprocess.run(
                ["ffmpeg", "-hide_banner", "-loglevel", "error", "-i",
                 str(directory / "speech.aiff"), "-af",
                 f"volume={float(config['pcm_gain'])},apad=pad_dur=1", "-ar", "44100",
                 "-ac", "2", "-f", "s16le", str(directory / "speech.pcm")],
                capture_output=True, check=True, timeout=60,
            )
            pcm = (directory / "speech.pcm").read_bytes()
            duration = len(pcm) / 176400
            devices = await pyatv.scan(
                asyncio.get_running_loop(), hosts=hosts, protocol=Protocol.AirPlay, timeout=3,
            )
            by_ip = {str(device.address): device for device in devices}
            if set(by_ip) != set(hosts):
                raise RuntimeError("Both HomePods must be reachable; discovered: " + ", ".join(by_ip))
            await spawn(["--ptp-daemon", "--if", local_ip], "clock")
            await wait_for(lambda: states["clock"].get("daemon_ready"), 3)
            for host in hosts:
                service = by_ip[host].get_service(Protocol.AirPlay)
                fifo = directory / host
                os.mkfifo(fifo, 0o600)
                pipe = os.open(fifo, os.O_RDWR | os.O_NONBLOCK)
                pipes.append(pipe)
                txt = " ".join(key + "=" + value for key, value in service.properties.items())
                process = await spawn(
                    ["--protocol", "airplay2", "--ap2-native", "--ptp", "--ptp-shared",
                     "--if", local_ip, "--cmdpipe", str(fifo), "--port", str(service.port),
                     "--volume", str(volume), "--txt", txt, host], host, asyncio.subprocess.PIPE,
                )

                async def feed(target):
                    target.stdin.write(pcm)
                    await target.stdin.drain()
                    target.stdin.close()

                tasks.append(asyncio.create_task(feed(process)))
            await wait_for(
                lambda: all(states[h].get("audio") and states[h].get("clock_ready") for h in hosts), 15,
            )
            start = int(time.time() * 1000) + 3000
            for pipe in pipes:
                os.write(pipe, f"START_UNIX_MS={start}\nACTION=START\n".encode())
            await wait_for(lambda: all("start_ms" in states[h] for h in hosts), 5)
            if any(states[h]["start_ms"] != start for h in hosts):
                raise RuntimeError("Receivers did not accept the common start time")
            await asyncio.sleep(max(0, start / 1000 - time.time()) + duration + 3)
            if any(p.returncode not in (None, 0) for p in processes):
                raise RuntimeError("AirPlay failed during playback: " + "\n".join(tail))
            for pipe in pipes:
                os.write(pipe, b"ACTION=DISCONNECT\n")
            return {"ok": True, "transport": "airplay2-shared-ptp", "volume": volume,
                    "hosts": hosts, "start_ms": start, "duration_seconds": round(duration, 3),
                    "receiver_start_ms": {h: states[h]["start_ms"] for h in hosts},
                    "audible_confirmation": "Transport acknowledgments only; listening verifies sound."}
    finally:
        for process in reversed(processes):
            if process.returncode is None:
                process.terminate()
        for process in processes:
            try:
                await asyncio.wait_for(process.wait(), 3)
            except asyncio.TimeoutError:
                process.kill()
                await process.wait()
        for task in tasks:
            if not task.done():
                task.cancel()
        await asyncio.gather(*tasks, return_exceptions=True)
        for pipe in pipes:
            os.close(pipe)


if __name__ == "__main__":
    import argparse
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("text")
    parser.add_argument("--volume", type=int)
    args = parser.parse_args()
    try:
        result = asyncio.run(speak(args.text, args.volume))
    except Exception as error:
        print(json.dumps({"ok": False, "error": str(error)}, ensure_ascii=False))
        raise SystemExit(1)
    print(json.dumps(result, ensure_ascii=False, indent=2))
