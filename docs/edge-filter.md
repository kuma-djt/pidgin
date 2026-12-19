# Edge filter: malformed? No passage

`pidgin-filter` sits between a feed and the network and lets through only messages that pass Pidgin's checks. A message that passes goes on unchanged, byte for byte. A message that fails is blocked before it uses any bandwidth, and Pidgin says which check it failed. Nothing is translated, and no TAK Server is needed.

Pidgin is alpha. Read [known-limits.md](known-limits.md#the-edge-filter) before you rely on it.

## What it checks

Each message goes through the same checks Pidgin runs before it translates anything: the adapter's decode (framing, checksums, lengths, the format's own value ranges, every field's rules) and the core's validation of the result. A message passes only when every record in it passes. For MAVLink that means:

| Blocked | Counted as |
|---|---|
| A frame that fails its checksum (CRC-16/MCRF4XX) | `bad_format /crc` |
| A frame cut short, or longer than its length byte says | `bad_format /len` |
| Bytes that do not start a MAVLink frame | `bad_format /magic` |
| A signed frame (the signature cannot be checked without the link key) | `not_allowed_value /incompat_flags` |
| A latitude past 90 degrees, a longitude past 180, a heading past 359.99 | `out_of_range /payload/lat` and so on |
| Any message other than GLOBAL_POSITION_INT (heartbeats, attitude, commands) | `not_allowed_value /msgid` |

The last row matters: Pidgin checks only the messages it maps, so on a MAVLink link only positions pass. Put the filter on a link that should carry positions to a COP, not on a ground station's control link.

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
{"totals":{"passed":1040,"blocked":2014,"by_reason":{"bad_format /crc":70,"bad_format /len":122,"not_allowed_value /msgid":1719,"out_of_range /payload/lat":40}}}
```

If the filter falls behind the feed, up to 1024 datagrams wait; past that each new one is dropped and a `{"dropped": n}` line says how many, as in `pidgin-tak --listen`.

From files instead of a live feed (`./pidgin-filter --adapter mavlink --registry ... --context ... <file-or-dir>...`) it checks each file as one message, prints the totals once at the end, and gives the same output on every run and every machine.

## How it is proven

- **Unit tests** (`adapters/src/bin/pidgin-filter.rs`): every frame pymavlink wrote passes, and every single-bit flip of each one is blocked; good frames around a corrupt one leave byte for byte, in order, and the corrupt one is counted under `bad_format /crc`.
- **CI, `tak` job**: a fresh ArduPilot SITL flight, with some frames broken on purpose (a bit flipped, cut short, a latitude past 90 re-encoded with a good checksum, garbage between frames), goes live through `pidgin-filter --listen --forward`. pymavlink decides which frames should pass, and the job fails unless the filter forwarded exactly those, byte for byte, and blocked and counted every other one ([ci/mavlink/filter_check.py](../ci/mavlink/filter_check.py)).
- **CI, `double-run hash` and `same bytes on every platform`**: the filter's output over every adapter's fixtures is the same on two runs and on Linux x86-64, Linux ARM64, macOS and Windows.
