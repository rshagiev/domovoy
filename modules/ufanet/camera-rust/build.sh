#!/bin/sh
set -eu
source_dir=$(CDPATH='' cd "$(dirname "$0")" && pwd)
# The ARM64 supervisor starts camera and lock listeners with serve-pair.
if [ "${1:-}" = arm64 ]; then
    HAP_BUILD_BINARY=${HAP_BUILD_BINARY:-kn1012-hap}
fi
export HAP_BUILD_MANIFEST="$source_dir/Cargo.toml" HAP_BUILD_BINARY="${HAP_BUILD_BINARY:-ufanet-camera}"
export HAP_BUILD_PATCH="$source_dir/hap-camera.patch"
export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-$source_dir/target}
exec sh "$source_dir/../locks-rust/build.sh" "$@"
