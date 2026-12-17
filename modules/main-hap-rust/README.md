# Preserve a Homebridge climate setup

Choose this path when moving the existing Royal Clima, Xiaomi purifier and exit switch graph into Rust. For a first pairing use [the simple bridge](../fresh-homekit/).

1. Back up the Homebridge configuration, cache and persist directory together. Keep the originals offline. Start with [the capture and check commands](../README.md#homekit-migration-and-exit-timer) from the parent directory.
2. Run `kn1012-home describe LAYOUT` locally. Compare accessory and service IDs. Use `kn1012-home check LAYOUT PERSIST` to validate the graph, signing key and existing controllers. Do not share that output.
3. In the deployment root, provide /var/lib/homebridge/config.json with one local AcFreedom device, /var/lib/homebridge/local-devices.json with the [purifier profile](../local-devices/purifier-rust/) and the [exit module](../exit-scene/scene-rust/) at /opt/homebridge/exit-scene/kn1012-exit-scene. Use `kn1012-home preflight LAYOUT PERSIST` to include device checks.
4. Stop the old publisher. Run `kn1012-home serve LAYOUT PERSIST LAN_IP` with the original private LAN address. Confirm mDNS discovery and TCP 52163. Read each device in Apple Home and verify rooms and automations survived. To roll back, stop this process and restore the old server and matching state.

The Rust server accepts existing paired controllers. Its HAP patches disable new Pair Setup. Never use a synthetic fixture identity on the LAN.
