# Edge filter: malformed? No passage

`pidgin-filter` sits between a feed and the network and lets through only messages that pass Pidgin's checks. A message that passes goes on unchanged, byte for byte. A message that fails is blocked before it uses any bandwidth, and Pidgin says which check it failed. Nothing is translated, and no TAK Server is needed.

Pidgin is alpha. Read [known-limits.md](known-limits.md#the-edge-filter) before you rely on it.

## What it checks

Each message goes through the same checks Pidgin runs before it translates anything: the adapter's decode (framing, checksums, lengths, the format's own value ranges, every field's rules) and the core's validation of the result. A message passes only when every record in it passes.

On MAVLink the filter passes any well-formed message, not just the positions Pidgin translates: heartbeats, attitude, commands, missions and the rest. It checks each frame's length and checksum, which needs a number (CRC_EXTRA) that MAVLink gives each message type, so it carries that number for all 390 message types in MAVLink's own `all` set, ArduPilot's included ([where they come from](../adapters/mavlink/README.md)). A GLOBAL_POSITION_INT, the one message Pidgin translates, also has its values checked. What is blocked:

| Blocked | Counted as |
|---|---|
| A frame that fails its checksum (CRC-16/MCRF4XX) | `bad_format /crc` |
| A frame cut short, or longer than its length byte says | `bad_format /len` |
| Bytes that do not start a MAVLink frame | `bad_format /magic` |
| A signed frame (the signature cannot be checked without the link key) | `not_allowed_value /incompat_flags` |
| A latitude past 90 degrees, a longitude past 180, a heading past 359.99 | `out_of_range /payload/lat` and so on |
| A message type outside that set | `not_allowed_value /msgid` |

The last row is a choice: without its CRC_EXTRA a message type the filter does not know cannot be told from a corrupt one, so it is blocked, and its line names the message ID. That covers a vendor's private messages and any type MAVLink adds after this build. A known type with new fields added at its end still passes.

For every message but GLOBAL_POSITION_INT the filter checks the frame, not the values in it: a GPS_RAW_INT with a latitude past 90 degrees and a good checksum passes.

The other feeds Pidgin reads (AIS, ADS-B, ASTERIX CAT062, CoT, KLV) are checked the same way with `--adapter ais` and so on.

## Run it

Point the feed at UDP port 14550 on this machine ([Getting MAVLink onto UDP](quickstart.md#getting-mavlink-onto-udp)), then:

```sh
./pidgin-filter --config examples/edge-filter/mavlink.json
```

It forwards every frame that passes to `udp:127.0.0.1:14551`; change `forward` in the config to the address the feed should go on to, such as a router or `pidgin-tak --listen`. The frames that pass in one datagram leave together in one datagram, in order.

## What it reports

Stdout gets one JSON line per blocked message, with its reasons, the time it arrived and its bytes in hex, so it can be looked at later:

```json
{"input":"udp:10.0.0.5:46210","received_at":{"s":1797379200,"ns":0},"hex":"fd1c00...","reasons":[{"code":"bad_format","detail":"checksum 0x30d2, the frame gives 0xcfd2","path":"/crc"}]}
```

About once a second, when anything changed, a totals line counts what passed and what was blocked, by reason:

```json
{"totals":{"passed":806,"blocked":593,"by_reason":{"bad_format /crc":549,"bad_format /len":11,"bad_format /magic":4,"not_allowed_value /incompat_flags":1,"not_allowed_value /msgid":18,"out_of_range /payload/hdg":2,"out_of_range /payload/lat":10,"out_of_range /payload/lon":1}}}
```

If the filter falls behind the feed, up to 1024 datagrams wait; past that each new one is dropped and a `{"dropped": n}` line says how many, as in `pidgin-tak --listen`.

From files instead of a live feed (`./pidgin-filter --adapter mavlink --registry ... --context ... <file-or-dir>...`) it checks each file as one message, prints the totals once at the end, and gives the same output on every run and every machine.

## How much traffic it can handle

[`ci/mavlink/filter_speed.py`](../ci/mavlink/filter_speed.py) measures it on the machine in front of you. It needs only Python 3 and takes about a minute. From the root of a clone of this repo:

```sh
python3 ci/mavlink/filter_speed.py --bin <path to pidgin-filter>
```

It sends frames over UDP faster and faster until one is lost, then reports the highest rate that held for 5 seconds with none lost, once for heartbeats (frame checks only) and once for positions (every value checked too). A real drone's stream is a mix, so its limit is between the two.

Measured on 2026-12-31 on a cloud server (4 cores of an Intel Xeon at 2.1 GHz), with the sender on the same machine: about 90,000 heartbeats a second, and 8,000 to 11,000 positions a second from run to run. **This is not a Raspberry Pi result.** No Pi has been measured yet; expect different numbers there.

It needs a `pidgin-filter` newer than v0.3.1, which blocks heartbeats. Until the next release, build one on the Pi with [Rust](https://rustup.rs) installed:

```sh
cargo build --manifest-path core/Cargo.toml --locked --release --bin pidgin-filter
python3 ci/mavlink/filter_speed.py --bin core/target/release/pidgin-filter
```

## How it is proven

- **Unit tests** (`adapters/src/bin/pidgin-filter.rs`): every sound frame pymavlink wrote passes, and every single-bit flip of each one is blocked; a message type no dialect defines is blocked and named; good frames around a corrupt one leave byte for byte, in order, and the corrupt one is counted under `bad_format /crc`.
- **CI, `tak` job**: a fresh ArduPilot SITL flight, with some frames broken on purpose (a bit flipped, cut short, a latitude past 90 re-encoded with a good checksum, garbage between frames), then a frame of every message type pymavlink knows, sound and with its checksum broken, goes live through `pidgin-filter --listen --forward`. pymavlink decides which frames should pass, and the job fails unless the filter forwarded exactly those, byte for byte, and blocked and counted every other one ([ci/mavlink/filter_check.py](../ci/mavlink/filter_check.py)).
- **CI, `double-run hash` and `same bytes on every platform`**: the filter's output over every adapter's fixtures is the same on two runs and on Linux x86-64, Linux ARM64, macOS and Windows.
