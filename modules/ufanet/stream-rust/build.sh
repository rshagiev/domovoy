#!/bin/sh
set -eu
src=$(CDPATH='' cd "$(dirname "$0")" && pwd)
manifest=$src/Cargo.toml
if [ "$1" = test ]; then
    exec cargo test --locked --manifest-path "$manifest"
fi
if { [ "$1" != arm64 ] && [ "$1" != packet-cost ] && [ "$1" != packet-cost-base ]; } || [ "$#" != 2 ]; then
    echo 'Usage: build.sh test | {arm64|packet-cost|packet-cost-base} OUTPUT' >&2
    exit 2
fi
command -v zig >/dev/null
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
printf '%s\n' '#!/bin/sh' 'exec zig cc -target aarch64-linux-musl "$@"' > "$work/cc"
printf '%s\n' '#!/bin/sh' 'exec zig ar "$@"' > "$work/ar"
# fdk-aac-sys 0.5 selects the host C++ runtime when cross compiling.
# Its codec objects have no C++ runtime references. Link statically with
# the musl target and fail at link time if that assumption ever changes.
cat > "$work/link" <<'LINK'
#!/bin/bash
args=()
for a in "$@"; do
    case "$a" in -lc++|-lstdc++) continue ;; esac
    args+=("$a")
done
exec rust-lld "${args[@]}"
LINK
chmod 700 "$work/cc" "$work/ar" "$work/link"
export CC_aarch64_unknown_linux_musl="$work/cc" AR_aarch64_unknown_linux_musl="$work/ar"
export CRATE_CC_NO_DEFAULTS=1 CFLAGS_aarch64_unknown_linux_musl="-O2 -fno-sanitize=all"
export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER="$work/link"
export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-"$src/target"}
mode=$1
output=$2
if [ "$mode" = arm64 ]; then
    set -- --bin ufanet-stream
    binary=ufanet-stream
else
    set -- --example packet-cost
    binary=examples/packet-cost
fi
if [ "$mode" = packet-cost-base ]; then
    set -- "$@" --config 'profile.release.package.aes.opt-level="z"' \
        --config 'profile.release.package.sha1.opt-level="z"' \
        --config 'profile.release.package.libsrtp.opt-level="z"'
else
    # RustCrypto AES detects ARM crypto extensions at runtime.
    export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_RUSTFLAGS="${CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_RUSTFLAGS:-} --cfg aes_armv8"
fi
cargo rustc "$@" --locked --manifest-path "$manifest" --release --target aarch64-unknown-linux-musl -- -C linker-flavor=ld.lld
cp "$CARGO_TARGET_DIR/aarch64-unknown-linux-musl/release/$binary" "$output"
