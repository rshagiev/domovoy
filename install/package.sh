#!/bin/sh
# Build outside the router. No device discovery or deployment.
set -eu
cd "$(dirname "$0")/.."
dest=${1:-.build/domovoy-arm64.tar.gz}
mkdir -p "$(dirname "$dest")"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-"$PWD/.build/target"}
sh modules/build-rust-router.sh "$work/bin"
cp install/matter.sh install/activate.sh "$work/"
COPYFILE_DISABLE=1 tar -czf "$dest" -C "$work" bin activate.sh matter.sh
shasum -a 256 "$dest"
