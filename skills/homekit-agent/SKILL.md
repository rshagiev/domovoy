---
name: domovoy
description: Read or control an owner's mapped Apple Home devices on macOS, verify results and use optional LAN drivers and synchronized HomePod speech.
---

Run from the Domovoy checkout. Read ../../docs/agents.md for enrollment.

* For “is the light on?”, find the alias with `./bin/home devices`, then run `./bin/home get ALIAS`. The inventory is static. Verify the requested characteristic has a fresh successful read. Report stale or partial results.
* For “turn off the desk lamp”, match room, accessory and service. Check the owner's writable list. Use `./bin/home light ALIAS off --dry-run` then the same command without the flag for an authorized write. Compare the returned power with the requested value. Re-read if the device needs time.
* For “what is the air quality?”, use `./bin/home purifier status` if enrolled. Quote the actual PM2.5 reading and unit. Speak only if requested. Use one `./bin/home say "…"` call to keep both speakers synchronized.
* For a requested camera check, open a fresh live viewer in Home.app. Confirm motion or a changing timestamp. Close it afterwards. A cached image cannot establish who is there now.
* When an owner requests an intercom diagnostic, use the Ufanet dry run. Reserve opening for an explicit request for that door. A positive provider response says nothing about the door's physical position.
* Do not infer access to cameras, microphones, other households, credentials, actuators or ongoing monitoring from this skill. Stop when user presence is required for pairing.
