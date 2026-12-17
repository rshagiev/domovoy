# How we optimized the shit out of a 512 MiB Wi-Fi router

The fastest version of our camera sender passed eight ordinary tests. Then we turned on the microphone and decoded the stream at the same time. Fifteen gaps in one run.

The fix was to let the sender go a little slower.

This is the story of moving a home onto a Keenetic Giga KN-1012. The router still had a day job. If answering the door made the network unreliable, we had built a bad router.

[Measurements](../benchmarks/measurements.csv) · [Raw packet timings](../benchmarks/packet-cost.csv) · [Streaming runs](../benchmarks/stream.csv) · [Run the checks](testing.md)

## First, get the house onto the router

We started with Homebridge and Node.js, Python helpers, Go services and FFmpeg. They got us a working house. By the time we started replacing them, Apple Home knew which switches belonged in which rooms. Throwing those identities away would also have meant repairing automations.

So we migrated one boundary at a time. Export the Homebridge graph. Check the accessory IDs and controller keys. Rebuild the graph in Rust. Stop the old listener before starting the new one. For the vacuum, import the old Matter fabric and verify the controller can still read its battery.

| Median across the whole router | Earlier stack | Rust deployment |
|---|---:|---:|
| RAM at idle | 354 MiB | 216 MiB |
| RAM with one live camera | 369 MiB | 224 MiB |
| CPU at idle | 23% | 17% |
| CPU with one live camera | 26% | 23% |

We got about 138 MiB back at idle. These November measurements were taken on different days. Background work can move both columns, especially CPU. They describe two deployments. They cannot isolate the effect of a programming language.

## The cost of doing nothing

After 576 connections, 410 reads and a 20-second pause, anonymous memory in three bridge processes had grown by 1,204 KiB. Releasing disconnected listeners and sharing the bridge executable brought that growth down to 56 KiB. Across successive builds the sum of process RSS after that workload went from 19,868 to 11,896 to 8,004 KiB. We folded the relay and push receiver into the supervisor and hosted the camera and lock listeners in one process.

A second surprise came from the shell scripts watching other programs. Replacing polling with event-driven monitors cut their anonymous memory from 684 to 132 KiB. The much bigger drop in summed RSS includes shared code pages counted more than once. We kept both figures in the data.

## Follow one frame

```mermaid
flowchart TB
  A[HTTPS camera feed] --> B[Read MP4 samples]
  B --> C[Copy H.264 video]
  B --> D[Encode AAC-ELD audio]
  C --> E[Shared playback clock]
  D --> E
  E --> F[Protect and pace SRTP packets]
  F --> G[Negotiated HomeKit sockets]
```

FFmpeg already copied the video. The win came from replacing the general-purpose sender on the common path. We kept FFmpeg for compatibility and used it as an independent decoder when checking our output.

| Peak RSS in KiB | Camera A, two runs | Camera B, two runs | Median |
|---|---|---|---:|
| FFmpeg 8.0.3 | 16,088 · 16,084 | 15,964 · 15,940 | 16,024 |
| Rust sender | 3,688 · 3,684 | 3,692 · 3,688 | 3,688 |

We sampled sender VmHWM every 200 ms through seven seconds of playback after the first packet. Loopback SRTP, MTU 1,240, mono AAC-ELD at 16 kHz, 512 samples and 24 kbit/s. One overlapping decoder run was replaced with an isolated repeat. Median sender CPU time fell from 0.684 to 0.570 seconds. First video packets took 1.50–2.80 seconds with FFmpeg and 1.06–2.55 with Rust. Those ranges overlap. The clear result is **4.35× lower peak RAM for the sender**.

## Where 6.8× actually came from

The CPU advertised ARM AES support. We enabled runtime detection, optimized AES, SHA-1 and libsrtp for speed and left most of the binary optimized for size. Both builds reused the packet buffer and used the same HomeKit protection profile.

For each build, eight batches of 4,000 packets, 1,240 bytes after protection. We alternated builds A–B–B–A. The timer excludes network I/O and codecs.

```text
Median time per batch
Base   ███████████████████████████  557.36 ms
Tuned  ████                          81.91 ms
```

That is 6.80× for [the packet loop](../modules/ufanet/stream-rust/examples/packet-cost.rs). In short real-stream trials, median sender CPU went from 0.564 to 0.356 seconds. Sending directly on negotiated sockets later cut parent context switches from 1,718 to 25 on camera A and 1,953 to 26 on camera B. No evidence there that a person answering the intercom saw the first frame sooner.

Some big ratios barely mattered. Reading a session went from 956 to 15 microseconds. Even combined with parsing call history, that saved less than ten seconds per day at one poll every ten seconds. A push notification could skip the wait for the next poll entirely. We kept polling as a fallback. End-to-end notification latency remains unmeasured.

## The regression

Large H.264 keyframes arrived in bursts. With faster encryption, the old pacing rule left too little time for other work. Waiting 700 microseconds every four fragments passed eight simple tests but produced those 15 gaps under load. At 1,200 microseconds we still saw one gap in six heavy runs. Yielding for one millisecond every two packets passed six heavy and six ordinary runs. Later versions paced frames against their presentation deadlines.

We recycled 8 KiB chunks inside a 512 KiB queue. Allocator traffic per packet fell by about 28%. RSS measures something different. We also increased playback lead from 360 to 560 ms. We deliberately spent 200 ms of latency to absorb jitter.

| Injected input stalls on two cameras | Long video / audio gaps | Worst video / audio interval |
|---|---:|---:|
| Previous | 8 / 8 | 166.98 / 295.58 ms |
| Candidate | 0 / 0 | 82.32 / 36.11 ms |
| Repeat | 0 / 0 | 81.24 / 34.59 ms |

Three router-only runs of the final candidate totaled **353 seconds, 171,253 RTP packets and 34,498 decoded PCM blocks**. No counted losses, reordering, clock errors or gaps beyond 100 ms video and 45 ms audio. In a separate Mac Home.app session we saw a 47 ms audio interval. A viewer also once showed a stale thumbnail until reopened. The loopback tests cannot establish audible continuity on an iPhone.

## What the person at home notices

An unresponsive AC used to hold up another client's purifier request. We isolated device work and embedded the two drivers. A simulator verified that the second client could read and write while the first waited. Then we measured actual reads.

| Median | Before | After |
|---|---:|---:|
| AC driver | 615 ms | 535 ms |
| Purifier driver | 436 ms | 412 ms |
| AC via HomeClaw | 3.91 s | 2.78 s |
| Purifier via HomeClaw | 2.59 s | 1.70 s |

Eight alternating rounds after warm-up for each driver. Only four HomeClaw calls per device per version, including Mac startup and network time. We kept the service-level and user-level results separate.

The test we care about most is still mundane. Open the camera, answer the door, close the viewer, and read the purifier while the router goes back to idle. That sequence catches failures a fast packet loop never will.
