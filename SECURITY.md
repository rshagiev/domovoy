# Private by default

Use your own devices and authorized accounts on a trusted LAN. Treat a shell-capable agent like an operator on that machine. Alias write lists apply only to mapped HomeClaw commands. Scenes, native tools, Shortcuts and vendor clients have independent permissions.

* Keep state in a private directory outside the checkout. Use mode 0700 on directories and 0600 on profiles. The Mac helpers also use Keychain. Local configuration under config/ is ignored.
* Never publish HomeKit persist files, Matter fabrics, QR codes, setup PINs, camera references, login responses, audio, video, device maps or raw logs. Redact even screenshots. Rotate exposed credentials through the appropriate provider.
* The media relay belongs on loopback. Keep router administration, pairing ports and discovery inside the LAN. Ufanet, Aqara MCP and cloud enrollment contact their respective providers. Check what your agent client sends to its model.
* Review commands in scene files and paths in the fresh bridge before running them. Never use automation to test a real door. Opening is an access command. Acknowledgement cannot tell you where the door is.
* Stop affected services before restoring state. Avoid two active copies of one bridge identity. Report vulnerabilities privately through GitHub when available. Do not post exploit details or personal data in issues.
