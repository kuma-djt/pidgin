# Quickstart: a MAVLink drone feed into TAK

This takes a drone's MAVLink telemetry (ArduPilot or PX4) and puts the drone on a TAK Server, where ATAK and WinTAK clients see it. It runs on a Raspberry Pi or any Linux, macOS or Windows machine.

Pidgin is alpha. Read [known-limits.md](known-limits.md) before you rely on anything it shows.

## 1. Get Pidgin

Download the archive for your machine from the [releases page](https://github.com/kuma-djt/pidgin/releases) and check it against `SHA256SUMS`:

| Machine | Archive |
|---|---|
| Raspberry Pi 3, 4, 5 or Zero 2 W with a 64-bit OS, other ARM64 Linux | `pidgin-<version>-linux-arm64.tar.gz` |
| x86-64 Linux | `pidgin-<version>-linux-x86_64.tar.gz` |
| Mac with Apple silicon | `pidgin-<version>-macos-arm64.tar.gz` |
| Windows (x86-64) | `pidgin-<version>-windows-x86_64.zip` |

```sh
sha256sum -c SHA256SUMS --ignore-missing
tar -xzf pidgin-<version>-linux-arm64.tar.gz
cd pidgin-<version>-linux-arm64
```

The Linux binaries are static: nothing else to install. Check your Pi runs a 64-bit OS with `uname -m` (it should say `aarch64`).

To build from source instead: install Rust, then `cd core && cargo build --release`. The binaries land in `core/target/release/`.

## 2. See the feed decode (no TAK yet)

Point the drone's telemetry at UDP port 14550 on this machine (see [Getting MAVLink onto UDP](#getting-mavlink-onto-udp)), then:

```sh
./pidgin-tak --config examples/mavlink-to-tak/dry-run.json
```

It prints one JSON line per MAVLink frame. GLOBAL_POSITION_INT frames come out `"result":"sent"` with the CoT event that would go to TAK; every other message is `quarantined` with its message ID named, because Pidgin maps positions only. Nothing is dropped without a line saying why. Stop it with Ctrl-C.

No drone handy? ArduPilot's simulator works: `sim_vehicle.py -v ArduCopter --out udp:<this machine>:14550`.

## 3. Get a client certificate from your TAK Server

TAK's streaming port (8089) takes TLS with a client certificate. On the TAK Server, an admin makes one with TAK's own script:

```sh
cd /opt/tak/certs
./makeCert.sh client pidgin
```

Copy three files into `examples/mavlink-to-tak/certs/`, taking the password off the key (TAK's default password is `atakatak`):

```sh
mkdir -p examples/mavlink-to-tak/certs
cp ca.pem examples/mavlink-to-tak/certs/ca.pem          # from /opt/tak/certs/files/
cp pidgin.pem examples/mavlink-to-tak/certs/client.pem  # from /opt/tak/certs/files/
openssl pkey -in pidgin.key -passin pass:atakatak -out examples/mavlink-to-tak/certs/client.key
chmod 600 examples/mavlink-to-tak/certs/client.key
```

## 4. Send to TAK

Edit `examples/mavlink-to-tak/mavlink-to-tak.json`: set `send` to your TAK Server's address and port 8089, and `server-name` to the name on its certificate (what TAK's `makeCert.sh server <name>` was given). Then:

```sh
./pidgin-tak --config examples/mavlink-to-tak/mavlink-to-tak.json
```

The drone shows up on every TAK client connected to that server as an unknown air track named `mavlink:<system id>`. About once a second, while it is sending, `pidgin-tak` asks TAK to confirm it has taken every event so far and prints `confirmed <n> events`. If TAK goes away it stops with an error; run it under systemd (below) so it starts again.

Every key in the config file is a `pidgin-tak` flag without its dashes. File paths are relative to the config file. Run `./pidgin-tak` with no arguments for the full list.

## 5. Run it at boot on a Pi

`examples/mavlink-to-tak/pidgin-mavlink-tak.service` is a systemd unit that runs step 4 at boot and restarts it if it stops. The install steps are at the top of the file. It assumes the archive was unpacked to `/opt/pidgin`.

## Getting MAVLink onto UDP

`pidgin-tak` listens for MAVLink on UDP. Anything that can forward MAVLink to a UDP address works:

- **Telemetry radio or flight controller on the Pi's serial or USB port:** [mavlink-router](https://github.com/mavlink-router/mavlink-router), for example `mavlink-routerd -e 127.0.0.1:14550 /dev/ttyUSB0:57600`.
- **MAVProxy:** `mavproxy.py --master=/dev/ttyUSB0 --out=udp:127.0.0.1:14550`.
- **A ground station on another machine:** QGroundControl and Mission Planner can forward MAVLink to a UDP address; send it to the Pi's address, port 14550.
- **Another port:** change `listen` in the config, for example `udp:0.0.0.0:14551` if a ground station already holds 14550 on this machine.

## Testing on a Pi

CI builds and tests the ARM64 binary on an ARM64 server, not on a Pi. [pi-test.md](https://github.com/kuma-djt/pidgin/blob/main/docs/pi-test.md) checks a release on a real Pi, from a blank SD card to a simulated drone on ATAK, and says what to send back.
