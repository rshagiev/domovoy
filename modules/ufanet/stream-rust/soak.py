"""Run inside the pilot chroot as homebridge. Uses real cameras, local sinks only."""
import argparse
import base64
from contextlib import ExitStack
import json
import os
import select
import socket
import struct
import subprocess
import sys
import time


class Sequence:
    """Track gaps across wrap, allowing late arrivals in a fixed 128-packet window."""
    def __init__(self):
        self.highest = None
        self.window = self.width = 0
        self.lost = self.reordered = self.duplicates = self.too_old = 0

    def observe(self, seq):
        if self.highest is None:
            self.highest = seq
            self.window = self.width = 1
            return
        delta = (seq - self.highest + 32768) % 65536 - 32768
        if delta > 0:
            self.lost += delta - 1
            self.width = min(128, self.width + delta)
            self.window = ((self.window << min(128, delta)) | 1) & ((1 << 128) - 1)
            self.highest = seq
        elif delta <= -128:
            self.too_old += 1
        elif self.window & (1 << -delta):
            self.duplicates += 1
        else:
            self.window |= 1 << -delta
            self.reordered += 1
            if -delta < self.width:
                self.lost -= 1
            else:
                self.lost += -delta - self.width
                self.width = 1 - delta


# SO_TIMESTAMPNS_OLD on the deployed 64-bit ARM Linux kernel. Some
# embedded Python builds omit the symbol. Do not guess on other ABIs.
def timestamp_option():
    if sys.platform == "linux" and os.uname().machine == "aarch64":
        return getattr(socket, "SO_TIMESTAMPNS", 35)
    return None


class Track:
    def __init__(self, resources, payload):
        self.socket = resources.enter_context(socket.socket(socket.AF_INET, socket.SOCK_DGRAM))
        self.socket.bind(("127.0.0.1", 0))
        self.timestamp_opt = timestamp_option()
        if self.timestamp_opt:
            try:
                self.socket.setsockopt(socket.SOL_SOCKET, self.timestamp_opt, 1)
            except OSError:
                self.timestamp_opt = None
        self.sender_gap = self.sender_frames = 0
        if payload == 99 and self.socket.getsockopt(socket.SOL_SOCKET, socket.SO_RCVBUF) < 256 * 1024:
            self.socket.setsockopt(socket.SOL_SOCKET, socket.SO_RCVBUF, 256 * 1024)
        self.plan = dict(port=self.socket.getsockname()[1], payload=payload,
                         ssrc=int.from_bytes(os.urandom(4), "big"),
                         keys=base64.b64encode(os.urandom(30)).decode())
        self.first = self.timestamp = self.source = None
        self.sequence = Sequence()
        self.latest_packet = None
        self.inverted = 0
        self.max_late_ms = self.max_depth = self.cross_frame = 0
        self.frames = self.packets = self.reports = self.clock_errors = 0
        self.rate = 90000 if payload == 99 else 16000
        self.last_frame = None
        self.interval_errors = []
        self.stalls = self.bursts = 0
        self.worst_interval = 0
        self.decoder = None

    def receive(self, elapsed):
        if self.timestamp_opt:
            data, control, _, peer = self.socket.recvmsg(2048, socket.CMSG_SPACE(16))
            stamp = next((b for level, kind, b in control
                          if level == socket.SOL_SOCKET and kind == self.timestamp_opt), None)
            if not stamp or len(stamp) < 16:
                raise RuntimeError("Missing kernel packet timestamp")
            sec, ns = struct.unpack_from("qq", stamp)
            arrival = sec + ns / 1e9
        else:
            data, peer = self.socket.recvfrom(2048)
            arrival = elapsed
        if self.source and peer != self.source.getsockname():
            raise RuntimeError("Incorrect HomeKit source port")
        if len(data) < 8:
            raise RuntimeError("Truncated header")
        if 192 <= data[1] <= 223:
            self.reports += 1
            return
        if data[1] & 127 != self.plan["payload"] or len(data) < 23:
            raise RuntimeError("Bad packet header")
        if self.first is None:
            self.first = round(elapsed, 3)
        seq = int.from_bytes(data[2:4], "big")
        stamp = int.from_bytes(data[4:8], "big")
        previous = self.sequence.reordered
        self.sequence.observe(seq)
        if self.sequence.reordered > previous:
            newest_stamp, newest_time = self.latest_packet
            self.inverted += arrival < newest_time
            self.max_depth = max(self.max_depth, (self.sequence.highest - seq) % 65536)
            self.cross_frame += stamp != newest_stamp
            self.max_late_ms = max(self.max_late_ms, 1000 * (arrival - newest_time))
        elif seq == self.sequence.highest:
            self.latest_packet = stamp, arrival
        self.packets += 1
        if self.decoder:
            self.decoder.send(data)
        if data[1] & 128:
            if self.timestamp is not None:
                delta = (stamp - self.timestamp) % 2**32
                if not 0 < delta < 2**31:
                    self.clock_errors += 1
                # Count completed frames, not individual fragments of a keyframe.
                interval = 1000 * (arrival - self.last_frame)
                self.interval_errors.append(abs(interval - 1000 * delta / self.rate))
                if interval > (100 if self.rate == 90000 else 45) and self.stalls < 4:
                    print("gap", self.rate, self.frames, round(elapsed, 3), "ms", round(interval, 2),
                          "RTP delta ms", round(1000 * delta / self.rate, 2), flush=True)
                self.stalls += interval > (100 if self.rate == 90000 else 45)
                self.bursts += interval < 10
                self.worst_interval = max(self.worst_interval, interval)
            self.last_frame = arrival
            self.timestamp = stamp
            self.frames += 1

    def direct(self, cleanup):
        self.source = cleanup.enter_context(socket.socket(socket.AF_INET, socket.SOCK_DGRAM))
        self.source.bind(("127.0.0.1", 0))
        self.source.setblocking(False)
        return dict(fd=self.source.fileno(), source="127.0.0.1:%s" % self.source.getsockname()[1],
                    target="127.0.0.1:%s" % self.plan["port"])

    def p95_error(self):
        if not self.interval_errors:
            return float("inf")
        return sorted(self.interval_errors)[int((len(self.interval_errors) - 1) * .95)]


class Reports:
    def __init__(self, video, audio):
        self.tracks = {b"quality_video": video, b"quality_audio": audio}
        self.partial = b""

    def update(self, data):
        lines = (self.partial + data).split(b"\n")
        self.partial = lines.pop()
        if len(self.partial) > 1024:
            raise RuntimeError("Bad worker status")
        for line in lines:
            key, _, fields = line.partition(b"=")
            if key in self.tracks:
                track = self.tracks[key]
                count, _, gap = map(int, fields.split())
                track.sender_frames = count
                track.sender_gap = max(track.sender_gap, gap)


def stop(child):
    if child.poll() is None:
        child.kill()
    child.wait()


class Levels:
    """Summarise decoded 20 ms blocks, retaining no audio."""
    def __init__(self):
        self.blocks = self.initial = self.zeros = self.run = self.longest = 0
        self.energy = 0

    def observe(self, pcm):
        if len(pcm) != 320:
            raise RuntimeError("Bad PCM block length")
        self.blocks += 1
        energy = sum(x * x for x in struct.unpack("<160h", pcm))
        self.energy += energy
        if energy:
            self.run = 0
        elif self.initial == self.blocks - 1:
            self.initial += 1
        else:
            self.zeros += 1
            self.run += 1
            self.longest = max(self.longest, self.run)


class Decode:
    # Feed the sender's encrypted AAC to a separate local decoder. Its only
    # destination is a loopback socket. Never forward anything to an intercom.
    def __init__(self, cleanup, binary, audio, samples):
        self.audio = audio
        self.samples = samples
        self.levels = Levels()
        self.sink = cleanup.enter_context(socket.socket(socket.AF_INET, socket.SOCK_DGRAM))
        self.sink.bind(("127.0.0.1", 0))
        self.sink.setblocking(False)
        plan = dict(audio.plan, port=self.sink.getsockname()[1], samples=samples)
        self.child = subprocess.Popen([binary, "--mic"], stdin=subprocess.PIPE,
                                      stdout=subprocess.DEVNULL, bufsize=0)
        cleanup.enter_context(self.child.stdin)
        cleanup.callback(stop, self.child)
        os.set_blocking(self.child.stdin.fileno(), False)
        self.write((json.dumps(plan) + "\n").encode())

    def write(self, data):
        if self.child.stdin.write(data) != len(data):
            raise RuntimeError("Local decoder backpressure")

    def send(self, packet):
        self.write(struct.pack("!H", len(packet)) + packet)

    def drain(self):
        while True:
            try:
                self.levels.observe(self.sink.recv(321))
            except BlockingIOError:
                return

    def finish(self):
        self.child.stdin.close()
        if self.child.wait(timeout=3):
            raise RuntimeError("Local decoder failed")
        self.drain()
        expected = self.audio.packets * self.samples // 320
        stats = self.levels
        print("AAC", self.samples, "PCM_blocks", stats.blocks, "expected", expected,
              "initial_zero_ms", stats.initial * 20, "later_zero_ms", stats.zeros * 20,
              "longest_later_zero_ms", stats.longest * 20,
              "rms", round((stats.energy / max(1, stats.blocks * 160)) ** .5, 1))
        if stats.blocks != expected or not stats.energy:
            raise RuntimeError("Missing or entirely silent decoded audio")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("relay", type=int)
    parser.add_argument("--direct", action="store_true", help="inherit HomeKit source sockets")
    parser.add_argument("--decode-audio", action="store_true", help="verify AAC using local PCM sinks")
    parser.add_argument("--binary", default="/ufanet/ufanet-stream")
    parser.add_argument("--seconds", type=int, default=60, choices=range(5, 601), metavar="5..600")
    args = parser.parse_args()
    with open("/var/lib/ufanet/go-locks/layout.json") as source:
        refs = list(json.load(source)["refs"].values())
    if len(refs) != 2:
        raise RuntimeError("Expected the two deployed cameras")
    with ExitStack() as cleanup:
        tracks = {}
        children = []
        reports = {}
        decoders = {}
        start = time.monotonic()
        for ref, samples in zip(refs, (480, 512)):
            video, audio = Track(cleanup, 99), Track(cleanup, 110)
            tracks[video.socket] = video
            tracks[audio.socket] = audio
            plan = dict(relay=args.relay, reference=ref, mtu=1240, kbps=24,
                        samples=samples, video=video.plan, audio=audio.plan)
            if args.decode_audio:
                audio.decoder = Decode(cleanup, args.binary, audio, samples)
                decoders[audio.decoder.sink] = audio.decoder
            ports = ()
            if args.direct:
                plan["direct"] = dict(video=video.direct(cleanup), audio=audio.direct(cleanup))
                ports = (video.source.fileno(), audio.source.fileno())
            child = subprocess.Popen([args.binary], stdin=subprocess.PIPE,
                                     stdout=subprocess.PIPE, pass_fds=ports)
            cleanup.enter_context(child.stdout)
            reports[child.stdout] = Reports(video, audio)
            cleanup.callback(stop, child)
            children.append(child)
            with child.stdin:
                child.stdin.write(json.dumps(plan).encode())
        inputs = [*tracks, *reports, *decoders]
        while time.monotonic() - start < args.seconds:
            if any(child.poll() is not None for child in children):
                raise RuntimeError("Media worker exited early")
            for sock in select.select(inputs, [], [], 0.1)[0]:
                if sock in decoders:
                    decoders[sock].drain()
                elif sock in tracks:
                    tracks[sock].receive(time.monotonic() - start)
                else:
                    data = os.read(sock.fileno(), 4096)
                    if not data:
                        raise RuntimeError("Worker closed its status pipe")
                    reports[sock].update(data)
        # Account for senders only. The chroot has no procfs and ru_maxrss
        # can include the Python parent before exec, so report CPU only.
        for child in children:
            if child.poll() is not None:
                raise RuntimeError("Media worker exited before collection")
            child.kill()
            _, status, usage = os.wait4(child.pid, 0)
            child.returncode = os.waitstatus_to_exitcode(status)
            print("cpu_ms", round((usage.ru_utime + usage.ru_stime) * 1000),
                  "voluntary_switches", usage.ru_nvcsw)
        for decoder in decoders.values():
            decoder.finish()
        for i, t in enumerate(tracks.values()):
            print(i, "first", t.first, "packets", t.packets, "frames", t.frames,
                  "reports", t.reports, "lost", t.sequence.lost, "reordered", t.sequence.reordered,
                  "inverted", t.inverted, "max_depth", t.max_depth, "cross_frame", t.cross_frame, "max_late_ms", round(t.max_late_ms, 3),
                  "duplicates", t.sequence.duplicates, "too_old", t.sequence.too_old,
                  "clock_errors", t.clock_errors,
                  "p95_error_ms", round(t.p95_error(), 2), "max_gap_ms", round(t.worst_interval, 2),
                  "stalls", t.stalls, "bursts", t.bursts,
                  "clock", "kernel" if t.timestamp_opt else "userspace",
                  "sender_frames", t.sender_frames, "sender_max_ms", t.sender_gap)
        if any(t.sequence.lost or t.sequence.duplicates or t.sequence.too_old
               or t.sequence.reordered or t.clock_errors or not t.reports or t.frames < (args.seconds - 5) * 10
               or t.first is None for t in tracks.values()):
            raise RuntimeError("Incomplete or discontinuous stream")
        if any(t.p95_error() > 10 or t.bursts or t.stalls
               or t.sender_gap > (100 if t.rate == 90000 else 45) for t in tracks.values()):
            raise RuntimeError("Uneven frame delivery")


if __name__ == "__main__":
    main()
