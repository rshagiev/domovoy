#!/bin/sh
set -eu
umask 077
root=${DOMOVOY_ROOT:-/opt/domovoy}
cd "$root/private"
bridge=$root/current/kn1012-roborock-matter
case "${1:-}" in
  init)
    "$bridge" init-state matter
    echo '{"map_id":0,"map_name":"Home","rooms":[]}' > matter/rooms.json
    ;;
  pair|run)
    [ -s device.json ] && [ -f matter/rooms.json ] || { echo "Missing device.json or rooms.json" >&2; exit 1; }
    address=${2:?Supply the LAN IPv6 address without brackets}
    "$root/current/kn1012-roborock" status device.json >/dev/null
    if [ "$1" = pair ]; then
      [ -t 1 ] || { echo "Use a private terminal for commissioning" >&2; exit 1; }
      set -- --test-commissioning
    else
      set --
    fi
    exec "$bridge" matter matter device.json "[$address]:5540" "$@"
    ;;
  *) echo "Usage: sh matter.sh init | pair LAN_IPV6 | run LAN_IPV6" >&2; exit 2 ;;
esac
