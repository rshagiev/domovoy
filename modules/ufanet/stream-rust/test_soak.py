from contextlib import ExitStack
import socket
import struct
import unittest

from soak import Levels, Reports, Sequence, Track


class SequenceTests(unittest.TestCase):
    def test_rollover_with_late_packet_and_duplicate(self):
        seen = Sequence()
        for seq in [65534, 0, 1, 65535, 65535]:
            seen.observe(seq)
        self.assertEqual((seen.lost, seen.reordered, seen.duplicates), (0, 1, 1))

    def test_previous_packet_does_not_fill_newer_hole(self):
        seen = Sequence()
        for seq in [100, 102, 99]:
            seen.observe(seq)
        self.assertEqual(seen.lost, 1)
        seen.observe(101)
        self.assertEqual(seen.lost, 0)

    def test_large_jump_stays_bounded(self):
        seen = Sequence()
        for seq in [1, 30000, 29999, 2]:
            seen.observe(seq)
        self.assertEqual((seen.lost, seen.reordered, seen.too_old), (29997, 1, 1))
        self.assertLessEqual(seen.window.bit_length(), 128)


class AudioTests(unittest.TestCase):
    def test_leading_silence_is_separate_from_later_gaps(self):
        levels = Levels()
        for value in [0, 0, 2, 0, 0, 4, 0]:
            levels.observe(struct.pack("<h", value) * 160)
        self.assertEqual((levels.initial, levels.zeros, levels.longest), (2, 3, 2))
        self.assertEqual(levels.energy, (4 + 16) * 160)
        with self.assertRaisesRegex(RuntimeError, "length"):
            levels.observe(bytes(319))


class DeliveryTests(unittest.TestCase):
    def test_partial_reports_and_peak_across_windows(self):
        with ExitStack() as cleanup:
            video, audio = Track(cleanup, 99), Track(cleanup, 110)
            reports = Reports(video, audio)
            reports.update(b"direct_ready\nquality_vid")
            reports.update(b"eo=250 1500 104\nquality_audio=250 250 33\n")
            reports.update(b"out_time_us=1234\nquality_video=500 2900 80\n")
            self.assertEqual((video.sender_frames, video.sender_gap), (500, 104))
            self.assertEqual((audio.sender_frames, audio.sender_gap), (250, 33))

    def test_kernel_timing_independent_of_reader(self):
        class Receiver:
            def __init__(self):
                self.seq = 0

            def recvmsg(self, *_):
                self.seq += 1
                packet = struct.pack("!BBHI", 128, 128 | 110, self.seq, self.seq * 480)
                stamp = struct.pack("qq", 42, self.seq * 30_000_000)
                return packet + bytes(18), [(socket.SOL_SOCKET, 35, stamp)], 0, None

        with ExitStack() as cleanup:
            audio = Track(cleanup, 110)
            audio.timestamp_opt = 35
            audio.socket = Receiver()
            audio.receive(1.0)
            audio.receive(1.3)
            self.assertAlmostEqual(audio.worst_interval, 30)
            self.assertEqual(audio.stalls, 0)

    def test_late_fragments_within_and_across_frames(self):
        class Receiver:
            packets = iter([(65534, 900), (1, 900), (65535, 900), (3, 1800), (2, 900)])

            def recvfrom(self, _):
                seq, stamp = next(self.packets)
                return struct.pack("!BBHI", 128, 99, seq, stamp) + bytes(18), None

        with ExitStack() as cleanup:
            track = Track(cleanup, 99)
            track.timestamp_opt = None
            track.socket = Receiver()
            for i in range(5):
                track.receive(i / 1000)
            self.assertEqual((track.sequence.reordered, track.max_depth, track.cross_frame), (2, 2, 1))
            self.assertAlmostEqual(track.max_late_ms, 1)

    def test_arrival_order_differs_from_kernel_timestamp_order(self):
        class Receiver:
            packets = iter([(100, 10), (102, 30), (101, 20)])

            def recvmsg(self, *_):
                seq, ns = next(self.packets)
                packet = struct.pack("!BBHI", 128, 99, seq, 900)
                stamp = struct.pack("qq", 42, ns * 1000)
                return packet + bytes(18), [(socket.SOL_SOCKET, 35, stamp)], 0, None

        with ExitStack() as cleanup:
            track = Track(cleanup, 99)
            track.socket = Receiver()
            track.timestamp_opt = 35
            for _ in range(3):
                track.receive(1.0)
            self.assertEqual((track.inverted, track.sequence.reordered, track.sequence.lost), (1, 1, 0))

    def test_direct_rejects_wrong_source_port(self):
        with ExitStack() as cleanup:
            track = Track(cleanup, 99)
            track.direct(cleanup)
            unexpected = cleanup.enter_context(socket.socket(socket.AF_INET, socket.SOCK_DGRAM))
            unexpected.sendto(bytes(32), track.socket.getsockname())
            track.socket.settimeout(1)
            with self.assertRaisesRegex(RuntimeError, "source port"):
                track.receive(1.0)


if __name__ == "__main__":
    unittest.main()
