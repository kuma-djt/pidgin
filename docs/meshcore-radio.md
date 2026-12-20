# Quickstart: MeshCore radios into TAK over USB

This puts the nodes of a MeshCore LoRa mesh on a TAK Server. One radio, running MeshCore's USB companion firmware, is plugged into the machine running Pidgin. Every node advertisement that radio hears, with a position in it, becomes a CoT event named by the node's own name. It runs on a Raspberry Pi or any Linux, macOS or Windows machine.

Pidgin is alpha. Read [known-limits.md](known-limits.md#meshcore) before you rely on anything it shows.

Pidgin only reads the radio. It sends the radio nothing, so it cannot change its settings or transmit through it.

## What you need

- A LoRa board MeshCore supports, for the frequency band where you are. These steps use a Heltec WiFi LoRa 32 V3, 915 MHz model, for the US.
- The antenna screwed on before the board gets power. A LoRa radio that transmits with no antenna can damage itself.
- A USB-C cable that carries data, not only power.
- Another MeshCore node to see on the map, with its location set or shared: a second radio with the phone app, or a repeater near you.
- Pidgin with serial input: a release after v0.2.0, or build from source (`cd core`, then `cargo build --release`; the binaries land in `core/target/release/`).

## 1. Flash the USB companion firmware

1. Plug the board in. Open the MeshCore web flasher, <https://flasher.meshcore.co.uk>, in Chrome or Edge.
2. Pick your board (Heltec V3) and the **companion** role for **USB** (serial), not Bluetooth or Wi-Fi. Pick the newest version.
3. Pick the board's serial port and flash. Wait for "Flash Complete".

On Windows, if no port shows up, install the Silicon Labs CP210x driver (the Heltec V3's USB chip) and plug the board in again.

## 2. Set the radio to your mesh's settings

A radio only hears nodes on the same frequency and settings. Ask your local mesh what it uses. In the US most MeshCore meshes use the **USA/Canada (Recommended)** preset: 910.525 MHz, bandwidth 62.5 kHz, spreading factor 7, coding rate 5. The firmware's built-in default (869.618 MHz) is a European frequency.

Set it, and the radio's name, with a MeshCore app connected to the board over USB, such as the web app at <https://app.meshcore.nz> in Chrome or Edge. Then disconnect the app and close it: only one program can hold the serial port at a time.

If your app cannot connect over USB, flash the Bluetooth companion role instead, set the radio from the phone app, then flash the USB companion role again **without a full erase**. Settings and the node's identity are kept.

## 3. Find the port

| Machine | Port |
|---|---|
| Raspberry Pi, Linux | `/dev/serial/by-id/usb-Silicon_Labs_CP2102...` (`ls /dev/serial/by-id/`; it keeps its name across reboots), or `/dev/ttyUSB0` |
| macOS | `/dev/cu.usbserial-...` (`ls /dev/cu.*`) |
| Windows | `COM3` or similar (Device Manager, Ports (COM & LPT)) |

On Linux your user needs to be in the `dialout` group to open the port: `sudo usermod -aG dialout $USER`, then log out and back in.

## 4. See the mesh decode (no TAK yet)

One command, with your port:

```sh
./pidgin-tak --config examples/meshcore-to-tak/dry-run.json --listen serial:/dev/ttyUSB0
```

On Windows, in PowerShell:

```powershell
.\pidgin-tak.exe --config examples\meshcore-to-tak\dry-run.json --listen serial:COM3
```

Pidgin sets the port (115200 baud, raw) and prints one JSON line per packet the radio hears, as it hears it:

- A node advertisement with a position comes out `"result":"sent"`, with the CoT event that would go to TAK. The event's `<contact callsign>` is the node's name.
- An advertisement with no position (location not set or not shared) is `refused`: TAK needs a point.
- Messages, channel traffic and anything else are `quarantined` as not mapped. They are encrypted, or carry no position.
- An advertisement whose signature does not verify is `quarantined`: someone wrote it with a key they do not hold.
- A `skipped_bytes` line counts bytes that were not a packet the radio heard: its own replies, and its boot text.

Nodes send advertisements on their own schedule, which can be hours apart. To see one now, send an advertisement from the other node's app.

Stop it with Ctrl-C.

## 5. Send to TAK

Get a client certificate from your TAK Server as in the [MAVLink quickstart](quickstart.md#3-get-a-client-certificate-from-your-tak-server), and put the three files in `examples/meshcore-to-tak/certs/`. Set `send` and `server-name` in `examples/meshcore-to-tak/meshcore-to-tak.json` to your TAK Server, then:

```sh
./pidgin-tak --config examples/meshcore-to-tak/meshcore-to-tak.json --listen serial:/dev/ttyUSB0
```

In ATAK or WinTAK each node shows as an unknown ground track (`a-u-G`) at its advertised position, labelled with its name. It goes stale an hour after the node's own time in the advertisement (`stale-after` in the config, in seconds). A node whose clock was never set reports a time in 2024 and shows stale at once.

## How this is proven

There is no radio in CI. The `tak` job plays a companion radio on a pseudo-terminal (`ci/meshcore/companion.py`), writing the serial stream MeshCore's firmware writes, laid out from its source: boot text, the radio's other frames, and every fixture packet in a received-packet frame. `pidgin-tak --listen serial:` reads it, sends to the official TAK Server, and CI checks that every packet came out once, in order, that every other byte was counted, and that TAK shows each node's position, time and name as an outside decoder reads them from the packet. The release builds run the same stream through the packaged example on Linux and macOS. Windows' serial path (`mode`, `\\.\COM3`) has no CI check yet.
