# Testing a release on a Raspberry Pi 5

CI builds and tests the ARM64 release on an ARM64 server, not on a Pi. These steps check a published release by hand on a real Raspberry Pi 5, from a blank SD card to a drone feed coming through. Part A takes about 30 minutes and needs nothing but the Pi. Parts B and C are optional and need a Windows PC, and a TAK Server for C.

Written for v0.3.0 on a Pi 5 with 8 GB. Another 64-bit Pi works the same way; say which one you used.

## What you need

- Raspberry Pi 5 with its 27 W USB-C power supply (a weaker supply makes the Pi throttle and warn), a microSD card of 32 GB or more, and a case with a fan or heatsink.
- A network the Pi can reach the internet on: Ethernet, or Wi-Fi you set up while flashing.
- A Windows PC with [Raspberry Pi Imager](https://www.raspberrypi.com/software/) and an SD card reader. PowerShell's built-in `ssh` and `scp` are enough to reach the Pi.

## Part A: the release passes on the Pi

### A1. Flash Raspberry Pi OS Lite (64-bit)

1. Open Raspberry Pi Imager. Choose device **Raspberry Pi 5**, then OS **Raspberry Pi OS (other) > Raspberry Pi OS Lite (64-bit)**, then the SD card.
2. When Imager offers to customise the OS, set:
   - hostname `pidgin-pi`
   - a username and password (you'll type these into `ssh`)
   - Wi-Fi name, password and country, unless you use Ethernet
   - your time zone
   - **SSH on, with password authentication**
3. Write the card, put it in the Pi, power it on, and give it two minutes for its first boot.

### A2. Log in from Windows

In PowerShell:

```powershell
ssh <username>@pidgin-pi.local
```

Answer `yes` to the fingerprint question. If `pidgin-pi.local` isn't found, look up the Pi's address in your router's device list and use that instead. Everything from here runs on the Pi.

### A3. Update and install git

```sh
sudo apt update && sudo apt full-upgrade -y && sudo apt install -y git
sudo reboot
```

Log in again after the reboot. Raspberry Pi OS Lite already has curl, Python 3 and OpenSSL, which the check uses.

### A4. Run the check

```sh
git clone https://github.com/kuma-djt/pidgin
cd pidgin
ci/release/pi_check.sh v0.3.0
```

It takes a minute or two. [`ci/release/pi_check.sh`](../ci/release/pi_check.sh):

1. Prints the board, CPU features, page size and OS.
2. Downloads `pidgin-0.3.0-linux-arm64.tar.gz` from the release and checks it against the release's `SHA256SUMS`.
3. Runs v0.3.0's own `ci/release/smoke.sh` on it, the same check CI runs on every platform: every binary over every fixture, then `pidgin-tak` sending over TLS with a client certificate to a stand-in TAK Server on the Pi, first from files and then live over UDP (1,500 MAVLink frames, every one accounted for).
4. Compares the output hashes with [`ci/release/expected/v0.3.0.sha256`](../ci/release/expected/v0.3.0.sha256): the bytes the release's four CI platforms all produced.

**A pass** ends with:

```
PASS: v0.3.0 on aarch64 gives the same bytes as every CI platform and sends over TLS
```

and the lines just above it include `files: 4 sent, stand-in got 4 events` and `live: 1500 of 1500 units, 1200 sent; confirmed 1200 events`. Anything else stops with a `FAIL` line or an error, and the lines above it say where.

Everything printed is also in `pi-check-v0.3.0/report.txt`.

## Part B (optional): a simulated drone through the Pi

This feeds a real autopilot's MAVLink, ArduPilot running in Mission Planner's simulator on Windows, into the Pi over your network.

1. On the Pi, start Pidgin in dry-run mode (it decodes and prints, and sends nothing):

   ```sh
   cd ~/pidgin/pi-check-v0.3.0/pidgin-0.3.0-linux-arm64
   ./pidgin-tak --config examples/mavlink-to-tak/dry-run.json | tee ~/pidgin/pi-check-v0.3.0/live.jsonl
   ```

2. On Windows, install [Mission Planner](https://ardupilot.org/planner/docs/mission-planner-installation.html), open its **Simulation** tab, pick a multirotor and start it ([ArduPilot's guide](https://ardupilot.org/planner/docs/mission-planner-simulation.html)).
3. Forward its MAVLink to the Pi: press **Ctrl+F**, click **MAVLink** (the MAVLink mirror), choose **UDP Client**, and give it the Pi's address and port `14550`. Menu names shift between Mission Planner versions; what matters is MAVLink going out over UDP to the Pi on 14550.
4. Arm and take off in Mission Planner (Actions tab), and fly it somewhere.

**A pass:** the Pi prints one JSON line per MAVLink frame. GLOBAL_POSITION_INT frames come out `"result":"sent"` with a CoT event whose `lat` and `lon` follow the simulated drone; every other message is `quarantined` with its message ID named. Leave it running a few minutes, then in a second SSH session note its memory and CPU:

```sh
ps -o rss,pcpu,etime,cmd -C pidgin-tak
```

Stop it with Ctrl-C. Any `{"dropped": n}` line means the Pi fell behind the feed: note it.

## Part C (optional): the drone on ATAK

Only with a TAK Server you can get a client certificate from. Follow [quickstart.md](quickstart.md) steps 3 and 4 inside `pi-check-v0.3.0/pidgin-0.3.0-linux-arm64`, keep Mission Planner forwarding as in Part B, and watch an ATAK or WinTAK client on that server.

**A pass:** an unknown air track named `mavlink:1` appears where Mission Planner shows the drone, moves with it, shows an altitude, and `pidgin-tak` prints `confirmed <n> events` about once a second.

## What to send back

1. `report.txt`. From PowerShell on Windows:

   ```powershell
   scp <username>@pidgin-pi.local:pidgin/pi-check-v0.3.0/report.txt .
   ```

2. From Part B, if you ran it: the `ps` line, how long it ran, any `dropped` lines, and `live.jsonl` (same `scp`, with `live.jsonl` in place of `report.txt`).
3. From Part C, if you ran it: a screenshot of the track on ATAK or WinTAK.
4. Anything that didn't match these steps, even if it worked in the end.

Send the report even on a fail: its last lines say where it stopped.
