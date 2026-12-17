# Xiaomi Air Purifier 4

Read PM2.5, temperature, humidity, power, fan settings and filter life over the LAN. The driver checks the model `xiaomi.airp.mp4` before sending changes.

Store the [private profile](../../README.md#start-with-a-read-only-device-check) outside the checkout. Use your own device's IP and 32 hexadecimal characters from its miIO token. The optional [Mac QR client](../../../docs/agents.md#aqara-xiaomi-and-roborock) keeps its credentials in Keychain separately.

```sh
cargo build --locked --release
profile="$HOME/.config/domovoy/purifier.json"
chmod 600 "$profile"
./target/release/kn1012-purifier status "$profile"
```

Expect `ok` true and a `status` object. Replace `status` with `on`, `off`, `auto`, `manual` or `speed-0` through `speed-11` only for requested changes. A speed request powers the appliance on and enters manual mode. Each update checks reported properties. If that check fails, read again before deciding whether to retry.

[New Apple Home switch](../../fresh-homekit/) · [Existing HomeKit graph](../../main-hap-rust/)
