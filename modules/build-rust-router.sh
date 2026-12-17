#!/bin/sh
set -eu

bridges_only=0
if [ "${1:-}" = --bridges-only ]; then bridges_only=1; shift; fi
if [ "$#" -ne 1 ]; then
    printf '%s\n' 'Usage: build-rust-router.sh [--bridges-only] OUTPUT_DIRECTORY' >&2
    exit 2
fi

source_dir=$(CDPATH='' cd "$(dirname "$0")" && pwd)
destination=$1
target=aarch64-unknown-linux-musl
cargo_tool=${CARGO:-cargo}
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
trap 'exit 1' INT TERM
mkdir "$work/binaries"

KN1012_ZIG=$(command -v "${ZIG:-zig}")
export KN1012_ZIG
export ZIG="$KN1012_ZIG"
export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-$source_dir/roborock-matter/matter-rust/target}
export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER=${CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER:-rust-lld}
export CC_aarch64_unknown_linux_musl="$work/cc"
export AR_aarch64_unknown_linux_musl="$work/ar"
export CRATE_CC_NO_DEFAULTS=1
export CFLAGS_aarch64_unknown_linux_musl='-O2 -fno-sanitize=all'
cat > "$work/cc" <<'WRAPPER'
#!/bin/sh
exec "$KN1012_ZIG" cc -target aarch64-linux-musl "$@"
WRAPPER
cat > "$work/ar" <<'WRAPPER'
#!/bin/sh
exec "$KN1012_ZIG" ar "$@"
WRAPPER
chmod 755 "$work/cc" "$work/ar"

build() {
    component=$1
    shift
    "$cargo_tool" build --locked --release --target "$target" \
        --manifest-path "$source_dir/$component/Cargo.toml" "$@"
}

copy_binary() {
    install -m 755 "$CARGO_TARGET_DIR/$target/release/$1" "$work/binaries/$1"
}

if [ "$bridges_only" = 0 ]; then
    build ac-freedom-rust --bin kn1012-aircon
    copy_binary kn1012-aircon
    build local-devices/purifier-rust --bin kn1012-purifier
    copy_binary kn1012-purifier
    build exit-scene/apple-tv-rust --bin kn1012-apple-tv
    copy_binary kn1012-apple-tv
    build exit-scene/scene-rust --bin kn1012-exit-scene
    copy_binary kn1012-exit-scene
    build roborock-matter/device-rust --bin kn1012-roborock
    copy_binary kn1012-roborock
    build roborock-matter/matter-rust --features bridge
    copy_binary kn1012-matter-import
    copy_binary kn1012-roborock-matter
    sh "$source_dir/ufanet/talkback-rust/build.sh" arm64 "$work/binaries/ufanet-talkback"
fi

# Static musl binaries. Only the six supervised bridge processes use this profile.
export CARGO_PROFILE_RELEASE_LTO=fat CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1
export CARGO_PROFILE_RELEASE_OPT_LEVEL=z CARGO_PROFILE_RELEASE_PANIC=abort
sh "$source_dir/ufanet/stream-rust/build.sh" arm64 "$work/binaries/ufanet-stream"
build ufanet/media-rust --bin ufanet-media
copy_binary ufanet-media
build ufanet/fcm-rust --bin ufanet-fcm
copy_binary ufanet-fcm
build ufanet/supervisor-rust --bin ufanet-supervisor
copy_binary ufanet-supervisor

HAP_BUILD_BINARY=kn1012-hap sh "$source_dir/ufanet/camera-rust/build.sh" arm64 "$work/binaries/kn1012-home"
ln "$work/binaries/kn1012-home" "$work/binaries/ufanet-locks"
ln "$work/binaries/kn1012-home" "$work/binaries/ufanet-camera"

for binary in "$work/binaries/"*; do
    format=$(LC_ALL=C file -b "$binary")
    case "$format" in
        *'ELF 64-bit'*'ARM aarch64'*'statically linked'*) ;;
        *) printf 'Unexpected format for %s: %s\n' "${binary##*/}" "$format" >&2; exit 1 ;;
    esac
done

(
    cd "$work/binaries"
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum ./* > "$work/SHA256SUMS"
    else
        shasum -a 256 ./* > "$work/SHA256SUMS"
    fi
    mv "$work/SHA256SUMS" .
)
mkdir "$destination"
for binary in "$work/binaries/"*; do
    case "${binary##*/}" in
        ufanet-camera|ufanet-locks) continue ;;
    esac
    cp -p "$binary" "$destination/"
done
ln "$destination/kn1012-home" "$destination/ufanet-locks"
ln "$destination/kn1012-home" "$destination/ufanet-camera"
printf 'Built Rust binaries for %s in %s\n' "$target" "$destination"
