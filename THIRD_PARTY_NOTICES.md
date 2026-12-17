# Third-party notices

## Home and climate

- [hap-rs 0.1.0-pre.15](https://github.com/ewilken/hap-rs/tree/bfc3aa30520663d9cf97ff7a5ab2ce608e614764), Elias Wilken. The HAP patch modifies this dual-licensed dependency. See the upstream [MIT](licenses/hap-MIT.txt) and [Apache-2.0](licenses/hap-Apache-2.0.txt) texts.
- [pyatv 0.17.0](https://github.com/postlund/pyatv/tree/v0.17.0), Pierre Ståhl, was used as a wire-protocol reference for Apple TV Companion and OPACK. See its [MIT license](licenses/pyatv-MIT.txt).
- [homebridge-ac-freedom 2.3.9](https://github.com/azadaydinli/homebridge-ac-freedom/tree/c69ab7db720efc9855bfc4e4e7783d0807803168), azadaydinli, was used as a reference for the local Broadlink protocol. Its [package metadata](https://github.com/azadaydinli/homebridge-ac-freedom/blob/c69ab7db720efc9855bfc4e4e7783d0807803168/package.json) declares MIT.
- [HAP-NodeJS](https://github.com/homebridge/HAP-NodeJS) is used by the optional Homebridge exporter and fixture generator.
## Roborock

The bridge uses the [Project CHIP rs-matter](https://github.com/project-chip/rs-matter/tree/199a3ef84a49ab87ca48c4f0c10e3fc399abb02a) stack, including its development attestation. Copyright belongs to the Project CHIP authors. See the upstream [Apache-2.0 license](licenses/rs-matter-Apache-2.0.txt). The other Rust dependencies retain the licenses declared in their own packages.
## Ufanet

- [hap-rs 0.1.0-pre.15](https://github.com/ewilken/hap-rs/tree/bfc3aa30520663d9cf97ff7a5ab2ce608e614764), Elias Wilken. The HAP patches modify this dual-licensed dependency. See the upstream [MIT](licenses/hap-MIT.txt) and [Apache-2.0](licenses/hap-Apache-2.0.txt) texts.
- [wavekat-sip 0.4.0](https://github.com/wavekat/wavekat-sip/tree/4c45d564d1c5fcd56d7f9544f7ce4642819cb8c9), WaveKat. The SIP compatibility patch modifies this [Apache-2.0](licenses/wavekat-Apache-2.0.txt) dependency.
- [HAP-NodeJS](https://github.com/homebridge/HAP-NodeJS) is used by the optional Homebridge exporter and fixture generator. [FFmpeg](https://ffmpeg.org/) is supplied separately and runs as an external program.

## Additional components

The fresh climate bridge uses [@homebridge/hap-nodejs](https://github.com/homebridge/HAP-NodeJS) via npm. The Xiaomi enrollment helper includes [Xiaomi Cloud Tokens Extractor](tools/xiaomi-cloud-tokens-extractor/provenance.json) under its [own license](tools/xiaomi-cloud-tokens-extractor/LICENSE). The [Music Assistant AirPlay CLI](tools/airplay-cli/provenance.json) is downloaded separately. The media worker links FDK AAC through fdk-aac-sys. Review its codec terms and applicable patent requirements before distributing binaries. Third-party sources retain their respective licenses.

Earlier public distributions from the same project include [keenetic-home-rs](https://github.com/rshagiev/keenetic-home-rs), [roborock-s7-matter-rs](https://github.com/rshagiev/roborock-s7-matter-rs) and [ufanet-homekit-rs](https://github.com/rshagiev/ufanet-homekit-rs).
