#!/bin/sh
# Run in a freshly unpacked directory on a trusted ARM64 Entware host.
set -eu
umask 077
cd "$(dirname "$0")"
base=${DOMOVOY_ROOT:-/opt/domovoy}
case "$base" in /*) ;; *) echo "Use an absolute root" >&2; exit 1 ;; esac
case "$(uname -m)" in aarch64|arm64) ;; *) echo 'Expected ARM64' >&2; exit 1 ;; esac
[ "$(uname -s)" = Linux ] || { echo 'Expected Linux' >&2; exit 1; }
[ "$#" = 1 ] || { echo "Usage: sh activate.sh RELEASE_NAME" >&2; exit 1; }
case "$1" in ''|.*|*[!a-zA-Z0-9._-]*) exit 1 ;; esac
(cd bin && sha256sum -c SHA256SUMS)
mkdir -p "$base/releases" "$base/private"
release=$base/releases/$1
mkdir "$release"
for name in kn1012-aircon kn1012-purifier kn1012-apple-tv kn1012-exit-scene kn1012-roborock kn1012-roborock-matter kn1012-matter-import kn1012-home ufanet-media ufanet-fcm ufanet-supervisor ufanet-stream ufanet-talkback; do
    cp "bin/$name" "$release/$name"
    chmod 755 "$release/$name"
done
ln "$release/kn1012-home" "$release/ufanet-locks"
ln "$release/kn1012-home" "$release/ufanet-camera"
cp bin/SHA256SUMS "$release/"
(cd "$release" && sha256sum -c SHA256SUMS)
if [ -e "$base/current" ] || [ -L "$base/current" ]; then
    echo "Staged $release. Existing selection unchanged."
else
    ln -s "$release" "$base/current"
    echo "Installed $release. No services started."
fi
