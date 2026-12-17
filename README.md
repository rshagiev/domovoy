# Domovoy

*A friendly spirit that runs on your router and talks to your devices.* · [Русский](README.ru.md)

Domovoy gives **AI agents** command-line access to home devices and exposes those devices to **Apple Home** through HomeKit and Matter. The Rust drivers and bridges run on a Keenetic Giga KN-1012 with 512 MiB of RAM. The agent tools run on macOS.

[Connect an agent to an existing Apple Home](docs/agents.md) · [Run a standalone Rust driver](modules/README.md) · [Install on Keenetic](docs/router.md)

## Device support

| Device | How Domovoy connects | What you can do |
|---|---|---|
| [Xiaomi Air Purifier 4](modules/local-devices/purifier-rust/) | Local miIO with a device token | Read PM2.5, temperature, humidity and filter life. Set fan speed or mode and verify the change. |
| [Royal Clima Sparta](modules/ac-freedom-rust/) | AC Freedom via Broadlink UDP on the LAN | Read room temperature, change the setpoint, adjust fan speed and airflow. |
| [Roborock S7](modules/roborock-matter/) | Local Roborock protocol with a device key, bridged to Matter | Choose rooms in Apple Home, switch between vacuum and mop presets, read battery and cleaning state. |
| [Ufanet intercom](modules/ufanet/) | Provider account → Rust relay → HomeKit | Get a doorbell notification, watch live H.264 video, talk to a visitor and send an unlock command. |
| [Apple TV](modules/exit-scene/apple-tv-rust/) | Paired Companion connection on the LAN | Discover the paired TV and put it to sleep. The Mac CLI also launches apps and sends remote commands. |
| [Two HomePods](docs/agents.md#speech-and-apple-tv) | macOS speech → AirPlay 2 | Speak through both speakers in sync using a shared clock. |
| [Apple Home accessories](docs/agents.md) | HomeClaw on macOS | Read sensors, control individual light channels and run scenes from the shell. |
| [Aqara](docs/agents.md#aqara-xiaomi-and-roborock) | Aqara Agent cloud MCP | List rooms and devices, query their state and call available vendor tools. |

## How an agent uses the data

**What caused the spike in PM2.5?** During a live session, the agent read rising particle levels from the Xiaomi purifier over the LAN. With permission, it also viewed the room in Home.app on the Mac and saw someone smoking a cigarette. That made cigarette smoke a likely explanation for the spike.

After [Xiaomi enrollment](docs/agents.md#aqara-xiaomi-and-roborock), each call returns one PM2.5 reading in µg/m³.

```sh
./bin/home purifier status | jq '.status.pm25_ug_m3'
```

The agent compares readings and interprets the live image. Domovoy does not monitor the camera in the background.

## How Apple Home reaches the devices

```mermaid
flowchart TB
  H[Apple Home]
  H -->|HomeKit| C[Climate bridge]
  H -->|Matter| V[Vacuum bridge]
  H -->|HomeKit| U[Intercom bridge]
  C --> X[Xiaomi purifier]
  C --> R[Royal Clima AC]
  V --> S[Roborock S7]
  U --> P[Ufanet cloud]
  style H fill:#215c51,color:#fff,stroke:#215c51
  classDef bridge fill:#ebf6f1,color:#124538,stroke:#88b6a7
  class C,V,U bridge
```

The three bridges run on the router and stay available when the Mac sleeps. For example, when you select **Kitchen** in Apple Home, the Matter bridge maps that room to a segment ID on the S7's saved map and sends the cleaning command over the LAN.

**Pairing limits.** The [Rust climate bridge](modules/main-hap-rust/) reuses existing Homebridge pairings. For a new installation, the [Node.js bridge](modules/fresh-homekit/) exposes power switches. Fresh S7 commissioning uses development credentials. [Ufanet HomeKit migration](modules/ufanet/docs/migration.md) needs a compatible two-panel layout and talkback needs push profiles. The camera relay works independently.

## First read from an existing Apple Home

On a Mac with Python 3.12, open HomeClaw and grant Home access. No router changes are needed. Run in a private terminal because the inventory contains room and device names.

```sh
git clone https://github.com/rshagiev/domovoy.git
cd domovoy
./bin/setup
./bin/map-home
./bin/home devices
./bin/home get device-1
```

Replace `device-1` with a lamp or sensor alias from the list. Check `refreshed`, `read_succeeded` and the requested characteristic. Generated aliases start read-only. [Enable selected writes](docs/agents.md) or [give these instructions to an agent](AGENTS.md).

## Performance on the KN-1012

| Measurement | Before | After |
|---|---:|---:|
| Whole router, median idle RAM across two deployments | 354 MiB | 216 MiB |
| One camera sender, median peak RSS, FFmpeg → Rust | 16,024 KiB | 3,688 KiB |
| Protect 4,000 SRTP packets, baseline → ARM AES tuning | 557 ms | 82 ms |

The router measurements were taken on different days. The packet benchmark excludes codecs and network I/O. [Engineering notes and raw measurements](docs/performance.md)

[Installation and rollback](docs/router.md) · [Tests](docs/testing.md) · [Privacy](SECURITY.md) · [MIT](LICENSE) · [Third-party notices](THIRD_PARTY_NOTICES.md)
