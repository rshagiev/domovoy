# Exit timer for an existing installation

This module can open a real entrance. The original HomeKit exit switch requests Apple TV sleep, waits 23 seconds and sends one intercom command. Turning the switch off during the delay cancels the pending door command. It does not undo the TV request. Late commands are dropped. There is a 60-second cooldown.

Run `cargo test --locked` for the simulated timer and dry-run argument tests. The original chroot expects a private mode-0600 /var/lib/homebridge/exit-scene.json with a single `intercom` field containing your 12-character lowercase hexadecimal reference, an authorized session under /var/lib/ufanet and the executable /ufanet/ufanet-media. Use `cargo build --release --locked` and `./target/release/kn1012-exit-scene check` inside the configured environment to verify provider access without opening the door.

The worker expects the original switch protocol. Never wire it into a new automation without the owner's explicit instruction. Check the actual door separately from the account acknowledgement.
