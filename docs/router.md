# Run Domovoy on a Keenetic Giga KN-1012

Start with one read-only driver. The package installs versioned static ARM64 Linux programs. It leaves network settings, OPKG startup, pairings and existing services alone. Running all the original HomeKit accessories requires their existing layouts. The steps below separate installing executables from commissioning a device.

## 1 · Prepare a host

On a fresh KN-1012 use a dedicated ext4 USB partition and enable open package support. Follow [Keenetic's Entware guide](https://support.keenetic.com/hero/kn-1012/en/20980-installing-the-entware-repository-on-a-usb-drive.html) to select the volume and set up authenticated shell access. If Entware already works, keep it. The KeeneticOS configuration CLI and the Entware Linux shell are different.

In the Linux shell, check `uname -m`, `df -h /opt`, `mount`, `command -v sha256sum` and `cat /proc/meminfo`. Expect aarch64, a writable ext4 mount and enough room for the archive, unpacked binaries and a second copy for rollback. Use a trusted private LAN. Check for existing processes on the same ports. Do not expose a management port to the internet.

## 2 · Build away from the router

Install current stable Rust with rustup, Zig 0.14.1, a native C/C++ toolchain, Git, curl, patch, tar, file and shasum. Reserve several GiB for build artifacts. From the checkout root on a Mac or Linux host run

```sh
rustup target add aarch64-unknown-linux-musl
zig version
sh install/package.sh
```

Copy `.build/domovoy-arm64.tar.gz` over an authenticated channel to a new private directory on the USB drive. Compare the printed SHA-256 with `sha256sum domovoy-arm64.tar.gz` there. Use your actual Entware host and SSH port. Example from the build machine, after creating the destination directory

```sh
scp -P "$ENTWARE_PORT" .build/domovoy-arm64.tar.gz "$ENTWARE_HOST:/opt/domovoy-stage/"
```

## 3 · Install and verify

In the Entware shell, from that new directory

```sh
cd /opt/domovoy-stage
tar xzf domovoy-arm64.tar.gz
sh activate.sh v1
cd /opt/domovoy/current
sha256sum -c SHA256SUMS
./kn1012-aircon status 192.168.50.12 02:00:00:00:00:12
```

Replace both addresses before the last command, or use one of the checks below instead. A successful driver returns JSON with `ok` true. If a timeout occurs, check the DHCP lease, LAN isolation and credentials. Do not try a write to diagnose a failed read.

| Goal | Next step |
|---|---|
| Air quality | Put [purifier.json](../modules/README.md) in `/opt/domovoy/private` with mode 0600. Run `./kn1012-purifier status /opt/domovoy/private/purifier.json` |
| Apple TV | Use `./kn1012-apple-tv check --stdin < /opt/domovoy/private/apple-tv.json` with the [Companion profile](../modules/README.md) |
| Vacuum | Read the [S7 profile](../modules/roborock-matter/) with `./kn1012-roborock status /opt/domovoy/private/device.json` |
| Camera | Set up [Ufanet enrollment and relay](../modules/ufanet/). Use `/opt/domovoy/current/ufanet-media` on the router. Transfer the authorized private session separately. Keep the relay on loopback |
| Apple Home | [Pair a simple climate switch](../modules/fresh-homekit/) on a compatible Node host or [migrate existing HAP state](../modules/README.md#homekit-migration-and-exit-timer) |

## 4 · Optional Matter commissioning

With the S7 status check passing, choose a stable private IPv6 address assigned to the LAN interface. Check `ip -6 addr` and replace the example. Allow LAN multicast DNS and UDP 5540. From the unpacked package run

```sh
sh matter.sh init
sh matter.sh pair fd12:3456:789a::10
```

Use the setup code in your private terminal within five minutes. Development attestation may be rejected by the controller. After successful pairing, stop the foreground process and use `sh matter.sh run fd12:3456:789a::10`. Verify battery state in Apple Home. Keep the state directory and never rerun init over it. [Map rooms](../modules/roborock-matter/#fresh-development-commissioning) using actual segment IDs. For an existing fabric use the importer instead.

```mermaid
flowchart LR
  A[Choose Kitchen] --> B[Matter Service Area]
  B --> C[Map room to segment]
  C --> D[S7 LAN command]
```

For continuous operation, copy the launcher to a stable location and supervise the verified `run` command with the existing service manager. Keep commissioning interactive. On startup wait for the disk, LAN address and device to be reachable. Do not replace the router's init script.

## 5 · Updates and recovery

Back up private state first. Stage a new archive in a separate directory and run `sh activate.sh v2`. It refuses reused version names and leaves an existing current link in place. Check the new driver directly in `/opt/domovoy/releases/v2`. Stop affected services, confirm `current` is a symlink with `ls -l`, then switch it with `cd /opt/domovoy && ln -sfn /opt/domovoy/releases/v2 current`. Restart and repeat the same reads. To roll back, switch to v1 and restore compatible state from backup with services stopped. Leave controller identities intact.

The original deployment uses a dedicated chroot for Ufanet and paths under /var/lib/homebridge for climate. The archive alone does not recreate that filesystem, generate FCM profiles or migrate HomeKit. A full fresh-disk deployment on separate hardware remains unverified.

[Run the offline installer test on ARM64 Linux](testing.md#test-the-installer-without-a-router) to validate a build before touching the router.
