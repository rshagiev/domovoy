# Give an agent a first successful read

A Mac with HomeClaw can operate an existing Apple Home independently of the router project. The agent needs a shell in this checkout. For camera viewing it also needs an authorized desktop session.

1. Install HomeClaw on macOS, open it and allow Home access. Check `homeclaw-cli status --json` and `python3 --version` (3.12 recommended). If the CLI is missing, enable it in your HomeClaw installation and check your PATH.
2. Run `./bin/setup` and `./bin/map-home`. The second command reads the inventory once and refuses to replace an existing map. Edit `config/home-devices.json` locally to rename a key such as `device-1` to `desk`. Reserve `purifier` and `vacuum` for the vendor clients.
3. Run `./bin/home get desk`. Look for a fresh read of the right service. For a multi-channel switch use the service UUID from that response. Copy it into `service_id` and allow only the names you want in `writable`. See [an example](../examples/home-devices.json). An empty list prevents mapped writes. A shell-capable agent can use other commands, so give it only the access you intend.
4. Validate with `./bin/home light desk off --dry-run`. To actually switch the lamp off, omit the flag. The CLI then reads the service again. Compare `power` with the request.

Give a coding agent the checkout and this first task.

> Read AGENTS.md. Find my desk lamp, tell me its current state and how many characteristics refreshed. Do not change anything.

For clients that load skills, point them at [SKILL.md](../skills/homekit-agent/SKILL.md). Use the checkout as the working directory. No model API key or MCP server is needed for these CLI calls.

## Optional connectors

Install only the dependencies you need. Run each group from the project root using Python 3.12.

### Speech and Apple TV

```sh
python3 -m venv .homekit-venv
.homekit-venv/bin/pip install pyatv==0.17.0
python3 install/airplay.py
```

The installer fetches the pinned Apple Silicon macOS helper and checks its SHA-256. Install FFmpeg, check `say -v '?'` for local voices, and edit `config/home-voice.json` with the two HomePod IPs and voice. Use `./bin/home say "Dinner is ready"` only when a real announcement is wanted. Playback can interrupt music.

```mermaid
flowchart LR
  A[Mac voice] --> B[One shared start time]
  B --> C[Left HomePod]
  B --> D[Right HomePod]
```

Independent playback sessions echoed in the test room. A shared AirPlay 2 PTP clock fixed that. UDP 319 and 320 must be available. Matching timestamps confirm scheduling. Listen to verify the sound.

For an already paired Apple TV, store the pyatv identifier and Companion credential as generic passwords in Keychain service `domovoy-apple-tv`, accounts `identifier` and `companion_credentials`. Use `./bin/appletv --help` and `./bin/appletv status`. Power state can be unknown. Never share raw pairing output. For screen sharing, set `AIRPLAY_DISPLAY_TARGET` to the display name. Run `./bin/airplay-display status` before using `extend`. The helper uses macOS Accessibility and English UI labels. Use `./bin/mac-app screens` to check displays. Stop only a sharing session you intend to end.

### Camera, intercom and microphone

Open the requested camera in Home.app and reopen the viewer if a thumbnail persists. Check a moving timestamp or a change in the scene. HomeClaw reads metadata. This workflow requires UI access for live pictures. [Ufanet](../modules/ufanet/) also has an independent snapshot relay. The microphone path carries Apple Home talkback during a call. There is no ambient microphone listener.

### Aqara, Xiaomi and Roborock

* For Aqara Agent MCP, store generic passwords under service `aqara-mcp`, accounts `mcp_url` and `api_key`. Use your official HTTPS endpoint on agent.aqara.com. Try `./bin/home aqara tools` then `./bin/home aqara status`. Raw tool calls may change devices.
* For a Xiaomi Air Purifier 4, run the Xiaomi group below. Open the temporary loopback URL privately and scan it in Mi Home. The helper uses Keychain and the local driver checks the device model.
* For Roborock, the [Rust driver](../modules/roborock-matter/) works with a local key. The optional Python client requires the account's `email`, `base_url`, `country` and `country_code` in Keychain service `roborock`. Use `./bin/home vacuum request-code`, then `finish-login` through the same command in a private terminal. Check `./bin/home vacuum devices` before status or movement. The client refuses movement with multiple robots.

```sh
python3 -m venv .miio-venv
.miio-venv/bin/pip install python-miio==0.5.12 requests colorama pycryptodome Pillow
./bin/home xiaomi-login --ip 192.168.50.13
./bin/home purifier status
```

```sh
python3 -m venv .roborock-venv
.roborock-venv/bin/pip install python-roborock==7.15.2
./bin/home vacuum status
```

### Scenes and Shortcuts

`./bin/home actions` lists local scenes. The [example](../examples/home-scenes.json) reads the desk alias with `./bin/home scene desk status`. Steps run as local programs. Inspect every argument before installing a scene. For existing macOS Shortcuts, use `./bin/homekit shortcuts` and `./bin/homekit run-shortcut "Name"`. Shortcuts can have physical effects.
