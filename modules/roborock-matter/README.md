# Roborock S7 Matter Bridge in Rust

Control a Roborock S7 over your local network and expose it as a Matter robot vacuum. The bridge reports battery and operational state, supports vacuum and mop presets, and can send the robot to selected room segments. The local driver also works as a standalone CLI.

The supported model is the original Roborock S7 (`roborock.vacuum.a15`). You need the robot's LAN address and its 16-character local key from your own account. The project does not provision Roborock cloud accounts or discover map names.

## Read the robot from the command line

Build with Rust 1.92 or newer and a C toolchain. Use a current stable toolchain for the pinned dependencies.

```sh
cargo build --locked --release --manifest-path device-rust/Cargo.toml
mkdir -p private
chmod 700 private
```

Create `private/device.json` with your own IP and local key, and set its permissions to `0600`. The example below uses placeholders.

```json
{
  "vacuum": {
    "ip": "192.168.50.20",
    "local_key": "REPLACE_WITH_KEY"
  }
}
```

```sh
chmod 600 private/device.json
./device-rust/target/release/kn1012-roborock status private/device.json
```

A successful response has `ok: true` and includes battery and the device state. The device connection stays on the LAN.

## Run the Matter bridge

```sh
cargo test --locked --manifest-path matter-rust/Cargo.toml --features bridge
cargo build --locked --release --manifest-path matter-rust/Cargo.toml --features bridge
```

### Existing Matter pairing

The importer reads the schema of the earlier Go bridge. Test a consistent SQLite snapshot before migrating. Use a copy that includes committed WAL data, or cleanly stop the old bridge before taking the snapshot.

```sh
bin=./matter-rust/target/release
"$bin/kn1012-matter-import" /path/to/matter.db --check
"$bin/kn1012-matter-import" /path/to/matter.db /path/to/new-store
"$bin/kn1012-roborock-matter" /path/to/old-state /path/to/new-store \
  private/device.json '[fd12:3456:789a::10]:5540'
```

Replace the example IPv6 ULA with an address bound to the host's LAN interface. The old setup directory supplies `commissioning.json` and `rooms.json`. The bridge listens on UDP 5540 and advertises over mDNS. Verify the previously paired controller can still read the robot. Keep the old SQLite database private for rollback.

### Fresh development commissioning

Use a dedicated state directory and a trusted LAN. This mode uses the upstream `rs-matter` test attestation. Controller support for test credentials varies. Fresh pairing with Apple Home is experimental. The existing-fabric migration and room control were tested separately.

```sh
bin=./matter-rust/target/release
"$bin/kn1012-roborock-matter" init-state state
printf '%s\n' '{"map_id":0,"map_name":"Home","rooms":[]}' > state/rooms.json
"$bin/kn1012-roborock-matter" state state private/device.json \
  '[fd12:3456:789a::10]:5540' --test-commissioning
```

Use the setup code shown in your private terminal within five minutes. After a successful commissioning, restart with the same state and omit `--test-commissioning`. Keep the state directory and device profile private.

An empty room list supports whole-home cleaning. To expose rooms, replace the example map ID and add entries of the form `{"id": 16, "name": "Kitchen"}` using real segment IDs from your robot's saved map. Recheck the IDs after changing the map.

## License

The project's code is [MIT](../../LICENSE). The pinned Matter stack is Apache-2.0. See [third-party notices](../../THIRD_PARTY_NOTICES.md).
