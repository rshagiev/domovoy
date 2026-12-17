# Domovoy

**Put a house spirit on your router.** · [Русский](README.ru.md)

In Slavic folklore, a *domovoy* looks after the house. This one runs on a Wi-Fi router with 512 MiB of RAM.

Ask an agent to check the air and tell you the reading through two HomePods. Pick a room for an old Roborock S7 in Apple Home. Answer the building intercom on your iPhone. Each works through a different protocol. This repo brings the drivers, bridges and agent tools together so you can take just the part you need.

**[Connect an agent](docs/agents.md)** · **[Install on a router](docs/router.md)** · **[Read the performance story](docs/performance.md)**

## Start with what you have

| I want to… | Start here | What you need |
|---|---|---|
| Give an agent access to my existing Apple Home | [Read a device](docs/agents.md) | Mac, HomeClaw, Python 3.12 |
| Control one appliance over the LAN | [Rust CLI examples](modules/README.md) | Mac or Linux, Rust, device credentials |
| Put climate controls in a new Apple Home setup | [Pair a power switch](modules/fresh-homekit/README.md) | Node.js and the Rust drivers |
| Run services while my Mac is asleep | [ARM64 installation](docs/router.md) | Keenetic Giga KN-1012, Entware on ext4 |
| Keep existing Homebridge pairings | [Migrate a compatible layout](modules/README.md#homekit-migration-and-exit-timer) | Matching exports and controller state |

### First read on a Mac

Open HomeClaw and grant it access to Apple Home. Run these commands from a private terminal. The map contains real room and device names.

```sh
git clone https://github.com/rshagiev/domovoy.git
cd domovoy
./bin/setup
./bin/map-home
./bin/home devices
./bin/home get device-1
```

Pick a sensor or lamp from the list. A live result includes `refreshed`, `read_succeeded` and service values. The generated aliases start with an empty write list. [Give your agent these instructions](AGENTS.md).

## What stays on when the Mac sleeps?

```mermaid
---
config:
  flowchart:
    subGraphTitleMargin:
      bottom: 18
---
flowchart TB
  subgraph Mac["Mac · optional"]
    A[AI agent] --> B[Home CLI]
    B --> C[HomeClaw]
    B --> D[HomePod speech]
  end
  C --> H[Apple Home]
  I[iPhone or Siri] --> H
  subgraph Router[" "]
    Hub["Router · always on"]
    K[HomeKit bridge]
    M[Matter bridge]
    U[Intercom bridge]
  end
  H --> Hub
  Hub --> K --> AC[AC and purifier]
  Hub --> M --> S[Roborock S7]
  Hub --> U --> P[Ufanet cloud]
  style Hub fill:#ebf6f1,color:#124538,stroke:#ebf6f1
  style H fill:#215c51,color:#fff,stroke:#215c51
  style Mac fill:#eef3fb,color:#193352,stroke:#9bafcb
  style Router fill:#ebf6f1,color:#124538,stroke:#88b6a7
```

The router runs the Rust services. Apple Home can still reach them when the agent goes offline. The Mac handles agent requests, live viewing in Home.app and synchronized speech. An agent can also call a LAN driver directly. Ufanet needs the provider's service. Aqara's optional MCP client uses the cloud.

## Pick a module

| Module | What works | Boundary |
|---|---|---|
| [Roborock S7](modules/roborock-matter/) | Local CLI, Matter vacuum and mop presets, room selection | Original S7. Fresh commissioning uses development credentials |
| [Ufanet](modules/ufanet/) | JPEG, live H.264, audio, doorbell, talkback and access commands | Relay works independently. HomeKit migration needs a compatible two-panel layout. Talkback needs push profiles |
| [Royal Clima](modules/ac-freedom-rust/) | Broadlink UDP control and readback | Tested on Sparta |
| [Xiaomi Air Purifier 4](modules/local-devices/purifier-rust/) | Air quality, power, fan and filter | miIO token for `xiaomi.airp.mp4` |
| [Apple TV](modules/exit-scene/apple-tv-rust/) | Discover a paired unit and request sleep | Companion pairing required |
| [Agent tools](docs/agents.md#optional-connectors) | Scenes, HomePod speech, Aqara, camera workflow and AirPlay display | macOS. Camera viewing uses Home.app |
| [Native HomeKit](modules/main-hap-rust/) | Reuse existing identities, rooms and automations | Migration only. Start [here](modules/fresh-homekit/) for a new climate switch |

## Why a router?

It was already on, already in the house, and had 512 MiB of RAM. We moved from Homebridge and a mix of Node.js, Go and Python services to Rust, then measured what still cost us memory and time.

| On the KN-1012 | Before | After |
|---|---:|---:|
| Whole router, idle RAM | 354 MiB | 216 MiB |
| One camera sender, median peak RSS | 16,024 KiB | 3,688 KiB |
| Protect 4,000 SRTP packets | 557 ms | 82 ms |

Separate experiments. The first is a cross-day observation. The last measures packet processing alone. [Read the experiments, regressions and raw numbers →](docs/performance.md)

[Installation and rollback](docs/router.md) · [Test instructions](docs/testing.md) · [Privacy](SECURITY.md) · [MIT](LICENSE) · [Third-party notices](THIRD_PARTY_NOTICES.md)
