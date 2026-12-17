# Royal Clima over local UDP

Read a Royal Clima Sparta that is already on Wi-Fi. Get its private IPv4 address and six-byte MAC from the DHCP lease. Reserve the lease and allow LAN UDP port 80. Run from this directory with current stable Rust.

```sh
cargo build --release --locked
ac=./target/release/kn1012-aircon
ip=192.168.50.12
mac=02:00:00:00:00:12
"$ac" status "$ip" "$mac"
```

Replace the example addresses first. Read `state.power`, `state.temperature` and `state.ambientTemp`. Target temperature accepts half-degree steps from 16 to 32 °C. For an intentional setpoint change, pipe a partial update into the driver.

```sh
printf '%s\n' '{"temperature":23.5}' | "$ac" set "$ip" "$mac"
"$ac" status "$ip" "$mac"
```

The driver merges the change with the appliance's fresh state and checks readback. Power is 0 or 1. Omit settings you want to preserve. See [the supported fields](src/lib.rs) for fan, airflow and display flags. Run `cargo test --locked` for the simulated exchange.

[New Apple Home switch](../fresh-homekit/) · [Existing HomeKit graph](../main-hap-rust/)
