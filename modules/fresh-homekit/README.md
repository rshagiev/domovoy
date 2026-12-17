# Pair a climate switch from scratch

This optional Node.js bridge exposes one power switch per appliance. It calls the Rust drivers and persists a new identity. It can run on a Mac or Linux host that stays awake. The production Rust migration bridge has richer climate controls and requires compatible Homebridge state. Never run two bridges for the same appliance by accident.

1. From [modules](../README.md), build and read your appliance. Use an absolute path to the executable on the host running this bridge.
2. Use Node.js 22.12+, 24 or 26 and npm. In this directory run `npm ci --ignore-scripts` then `npm test`.
3. Create a private directory outside the checkout with mode 0700. Save an array like this as `devices.json` there. Remove appliances you do not own. Keep names unique and stable. The profile format is in [the driver guide](../README.md).

```json
[
  {"kind":"aircon","name":"Study AC","binary":"/opt/domovoy/current/kn1012-aircon","ip":"192.168.50.12","mac":"02:00:00:00:00:12"},
  {"kind":"purifier","name":"Air purifier","binary":"/opt/domovoy/current/kn1012-purifier","profile":"/opt/domovoy/private/purifier.json"}
]
```

4. In a private interactive terminal run `node bridge.cjs /private/path/devices.json /private/path/hap`. A new state directory gets a random PIN and bridge identifier. Use Apple Home → Add Accessory → More Options → Domovoy and enter the PIN. Use a trusted LAN with mDNS and TCP 52164. If pairing fails, check the firewall and local network access.
5. Check the switch against the CLI read. Restart with the same paths to retain pairings. Ctrl-C stops the service. Remove the bridge from Home only if you intend to unpair it.

Tested with a simulated driver through the HAP characteristic handlers. Pairing this new bridge with a physical iPhone remains unverified. Keep the PIN and state private. Only use trusted configuration files because they select local executables.
