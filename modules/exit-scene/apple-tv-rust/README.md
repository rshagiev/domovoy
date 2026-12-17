# Apple TV Companion

Use a previously established Companion pairing to verify an Apple TV on the local network and optionally put it to sleep. This program discovers Bonjour endpoints and checks the pairing before selecting a device.

Create a file outside the repository containing `{"credentials":"YOUR_COMPANION_CREDENTIAL_STRING","address":"192.168.50.15"}`. The address is optional. Obtain the credentials from your own pairing using [pyatv](https://github.com/postlund/pyatv). Keep pairing output private.

```sh
cargo build --release --locked
profile="$HOME/.config/domovoy/apple-tv.json"
chmod 600 "$profile"
./target/release/kn1012-apple-tv check --stdin < "$profile"
```

For an intentional sleep request, replace `check` with `sleep`. Acknowledgement confirms command delivery. Observe the display separately. For app launching, remote buttons or Mac display sharing use [the Mac tools](../../../docs/agents.md#speech-and-apple-tv).
