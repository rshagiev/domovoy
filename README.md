# Domovoy

**Give your AI agent and Apple Home a common language for your devices.**

[Русский](README.ru.md)

Ask an agent to check the air, adjust the AC, or start a robot vacuum. Domovoy connects supported devices through native Rust drivers, HomeKit and Matter, with command-line tools on macOS. The bridges run on a Keenetic Giga KN-1012 with just 512 MiB of RAM.

[Connect an agent to an existing Apple Home](docs/agents.md) · [Run a standalone Rust driver](modules/README.md) · [Install on Keenetic](docs/router.md)

[See how the agent, router and Apple Home connect ↓](#where-the-agent-runs-and-how-it-reaches-devices)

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

## Where the agent runs and how it reaches devices

```mermaid
---
config:
  flowchart:
    nodeSpacing: 22
    rankSpacing: 36
    subGraphTitleMargin:
      bottom: 14
---
flowchart TB
  subgraph Mac["Mac · macOS"]
    A["AI agent"] --> D["Local drivers"]
    A --> V["Speech"]
    A --> H["HomeClaw · Home.app"]
  end
  D -->|miIO| X["Xiaomi purifier"]
  V -->|AirPlay 2| P["HomePods"]
  H --> AH["Apple Home"]
  I["iPhone · Siri"] --> AH
  subgraph K[" "]
    Router["Keenetic KN-1012 · Rust"]
    C["Climate bridge"]
    R["Vacuum bridge"]
    U["Intercom bridge"]
  end
  AH --> Router
  Router -->|HomeKit| C
  Router -->|Matter| R
  Router -->|HomeKit| U
  C --> X
  C --> AC["Royal Clima"]
  R --> S["Roborock S7"]
  U --> F["Ufanet cloud"]
  style A fill:#234f91,color:#fff,stroke:#234f91
  style AH fill:#215c51,color:#fff,stroke:#215c51
  style Mac fill:#eef3fb,color:#193352,stroke:#9bafcb
  style Router fill:#215c51,color:#fff,stroke:#215c51
  style K fill:#ebf6f1,color:#124538,stroke:#88b6a7
```

**Direct control.** On the Mac, the agent can read PM2.5 from Xiaomi over miIO, set the AC temperature over Broadlink UDP or send a room ID to the S7. These calls go straight to the device over the LAN. The agent can also speak through two HomePods over AirPlay 2.

**Through Apple Home.** The agent uses HomeClaw for accessory reads and writes, and Home.app for live camera video. An iPhone or Siri can use the same Apple Home accessories independently. When you select **Kitchen**, the Matter bridge on the router translates the room into a segment ID on the S7’s map.

**Coming soon · Agent tools on the router.** The Rust bridges already work while the Mac sleeps. We plan to move the agent’s local device tools onto the Keenetic so it can issue LAN commands without an always-on Mac. HomeClaw and the Home.app viewer currently require macOS.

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
