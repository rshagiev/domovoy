#!/bin/sh
# On an ARM64 Linux host, test in a fresh private directory without LAN access.
set -eu
archive=$(cd "$(dirname "$1")" && pwd)/$(basename "$1")
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cd "$work"
tar xzf "$archive"
export DOMOVOY_ROOT=$work/domovoy
sh activate.sh one
cd "$DOMOVOY_ROOT/current"
sha256sum -c SHA256SUMS
test kn1012-home -ef ufanet-camera
test kn1012-home -ef ufanet-locks
cd "$work"
sh matter.sh init
test -s domovoy/private/matter/commissioning.json
test -s domovoy/private/matter/unique-id
if sh matter.sh init; then exit 1; fi
sh activate.sh two
test "$(readlink domovoy/current)" = "$DOMOVOY_ROOT/releases/one"
if sh activate.sh one; then exit 1; fi
printf x >>bin/kn1012-purifier
if sh activate.sh bad; then exit 1; fi
test ! -e domovoy/releases/bad
