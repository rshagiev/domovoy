# Reproduce the checks

From the repository root, use a current stable Rust toolchain, C/C++, curl, patch, Python 3.12 and Node 24. The Rust helper scripts download and verify pinned upstream sources before patching them.

```sh
python3 tests/check.py
python3 benchmarks/check.py
(cd modules/ufanet/stream-rust && python3 -m unittest test_soak)
(cd modules/fresh-homekit && npm ci --ignore-scripts && npm test)
export CARGO_TARGET_DIR="$PWD/.build/target"
for c in ac-freedom-rust local-devices/purifier-rust exit-scene/apple-tv-rust exit-scene/scene-rust roborock-matter/device-rust ufanet/media-rust ufanet/fcm-rust ufanet/supervisor-rust ufanet/stream-rust
do
  cargo test --locked --manifest-path "modules/$c/Cargo.toml" || exit 1
done
for c in main-hap-rust ufanet/camera-rust ufanet/locks-rust ufanet/talkback-rust
do
  sh "modules/$c/build.sh" test || exit 1
done
cargo test --locked --manifest-path modules/roborock-matter/matter-rust/Cargo.toml --features bridge
```

Matter generates a large set of clusters. Build it separately on memory-constrained machines. Unset CARGO_TARGET_DIR before following the standalone module guides, which assume Cargo's default paths.

## Packet microbenchmark

Use the [router build tools](router.md) and a clean shell without custom Rust flags. From modules/ufanet/stream-rust run

```sh
out=$(mktemp -d)
sh build.sh packet-cost-base "$out/base"
sh build.sh packet-cost "$out/fast"
```

Transfer both executables to an isolated folder on the ARM64 host. Run `./base && ./fast && ./fast && ./base`. Save each group of four microsecond values in [the CSV format](../benchmarks/packet-cost.csv). Compare medians under the same load. The historical measurements used Rust 1.94.0 and Zig 0.14.1.

## Live validation

With authorization, in the original two-camera chroot use `python3 soak.py 45400 --direct --decode-audio --seconds 120` from the stream module. Supply the actual loopback relay port. This expects /var/lib/ufanet/go-locks/layout.json and /ufanet/ufanet-stream. It requests real streams. It does not open a door. Record loss, reordering, audio blocks and maximum sender gaps. Separately reopen each Home viewer and verify a changing picture. End the session and check the workers exit.

For a new deployment record router memory and CPU at idle, under one live stream and again after closing it. Keep the stream, duration and other traffic comparable. Inspect VmHWM and RssAnon in /proc/PID/status separately from whole-router usage. The historical table contains cross-day observations and individual experiments, not a required test threshold.

## Test the installer without a router

Transfer the archive and [installer test](../tests/install.sh) to a disposable ARM64 Linux machine. Run `sh install.sh /path/to/domovoy-arm64.tar.gz`. The test uses a temporary installation root, checks all 15 executable names and shared inodes, creates a development Matter identity and checks refusal to overwrite it. It stages a second version and deliberately corrupts a copy of one binary. The final checksum warning is expected. Check the exit code. This exercises no physical appliances.
