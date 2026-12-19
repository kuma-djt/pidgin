"""A recorded flight, broken on purpose, through pidgin-filter --listen: pymavlink and MAVLink's
own field limits decide which frames should pass, and pidgin-filter must agree on every one.

CI only; pymavlink (LGPL-3.0) is not a dependency of any crate. The flight dir holds one MAVLink
frame per file, cut by pymavlink (ci/mavlink/fly.py). Each frame goes out in a datagram of its
own, some of them broken first, with a fixed seed:

- one bit flipped anywhere but the length byte (CRC-16 catches every single-bit error, and
  pymavlink must refuse it too),
- cut short (pymavlink reads no message from it),
- a GLOBAL_POSITION_INT re-encoded by pymavlink with a latitude past 90 degrees: a sound frame
  whose value MAVLink's degE7 latitude cannot hold,
- and garbage datagrams that start no frame.

Passes: an unbroken GLOBAL_POSITION_INT whose fields are in MAVLink's ranges, and nothing else
(pidgin-filter passes only what Pidgin maps; every other message is blocked as not mapped).
Checked: the forwarded datagrams are exactly those frames, byte for byte and in order; every
other datagram has a blocked line holding its bytes; the totals add up.

    filter_check.py --bin PIDGIN_FILTER --flight DIR --registry FILE --context FILE
"""

import argparse
import json
import os
import random
import socket
import subprocess
import sys
import tempfile
import time

# ArduPilot's dialect: the common set plus the messages ArduPilot adds, so every frame the SITL
# flight sends is one pymavlink can check.
from pymavlink.dialects.v20 import ardupilotmega as mavlink2

LISTEN, FORWARD = 14560, 14561


def parse(datagram):
    """Every message pymavlink reads from one datagram. It reads bad bytes as BAD_DATA, and a
    message ID it does not know as UNKNOWN_<id>, unchecked: there is no CRC_EXTRA to check it."""
    parser = mavlink2.MAVLink(None)
    parser.robust_parsing = True
    return parser.parse_buffer(datagram) or []


def read(datagram):
    """The messages pymavlink reads from one datagram with their checksum checked."""
    return [m for m in parse(datagram) if m.get_type() != "BAD_DATA" and not m.get_type().startswith("UNKNOWN_")]


def passes(datagram):
    """One sound, unsigned GLOBAL_POSITION_INT, every field in MAVLink's range."""
    msgs = read(datagram)
    if len(msgs) != 1 or msgs[0].get_type() != "GLOBAL_POSITION_INT" or msgs[0].get_signed():
        return False
    m = msgs[0]
    return abs(m.lat) <= 900_000_000 and abs(m.lon) <= 1_800_000_000 and (m.hdg < 36_000 or m.hdg == 65_535)


def broken(frames, rng):
    """(datagram, how it was broken or None), in send order."""
    out = []
    for frame in frames:
        if rng.random() < 0.02:
            junk = bytes([rng.choice([b for b in range(256) if b not in (0xFD, 0xFE)])])
            out.append((junk + rng.randbytes(rng.randrange(0, 40)), "garbage"))
        roll = rng.random()
        if roll < 0.06:
            b = bytearray(frame)
            at = rng.choice([i for i in range(len(b)) if i != 1])
            b[at] ^= 1 << rng.randrange(8)
            out.append((bytes(b), "bit flipped"))
        elif roll < 0.10:
            out.append((frame[: rng.randrange(1, len(frame))], "cut short"))
        elif roll < 0.14 and [m.get_type() for m in read(frame)] == ["GLOBAL_POSITION_INT"]:
            m = read(frame)[0]
            enc = mavlink2.MAVLink(None, srcSystem=m.get_srcSystem(), srcComponent=m.get_srcComponent())
            enc.seq = m.get_seq()
            bad = enc.global_position_int_encode(m.time_boot_ms, 910_000_000, m.lon, m.alt, m.relative_alt,
                                                 m.vx, m.vy, m.vz, m.hdg)
            out.append((bytes(bad.pack(enc)), "latitude past 90"))
        else:
            out.append((frame, None))
    return out


def main():
    p = argparse.ArgumentParser()
    p.add_argument("--bin", required=True)
    p.add_argument("--flight", required=True)
    p.add_argument("--registry", required=True)
    p.add_argument("--context", required=True)
    a = p.parse_args()
    frames = [open(os.path.join(a.flight, n), "rb").read() for n in sorted(os.listdir(a.flight))]
    sent = broken(frames, random.Random(19))
    for datagram, how in sent:
        if how in ("bit flipped", "cut short", "garbage") and read(datagram):
            sys.exit(f"pymavlink reads a message from a datagram {how}: {datagram.hex()}")
        if how is None and [m.get_type() for m in parse(datagram)].count("BAD_DATA"):
            sys.exit(f"pymavlink reads the flight's own frame as bad data: {datagram.hex()}")
    want = [d for d, _ in sent if passes(d)]

    out = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    out.setsockopt(socket.SOL_SOCKET, socket.SO_RCVBUF, 1 << 22)
    out.bind(("127.0.0.1", FORWARD))
    out.settimeout(0.2)
    filt = subprocess.Popen(
        [a.bin, "--adapter", "mavlink", "--registry", a.registry, "--context", a.context,
         "--listen", f"udp:127.0.0.1:{LISTEN}", "--forward", f"udp:127.0.0.1:{FORWARD}"],
        stdout=(log := tempfile.TemporaryFile("w+")), stderr=subprocess.STDOUT)
    time.sleep(1)
    feed = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    got = []

    def drain():
        while True:
            try:
                got.append(out.recv(65_536))
            except TimeoutError:
                return

    for i, (datagram, _) in enumerate(sent):
        feed.sendto(datagram, ("127.0.0.1", LISTEN))
        time.sleep(0.001)  # a ground link's pace, not a burst that overflows the socket buffer
        if i % 200 == 199:
            drain()
    end = time.monotonic() + 30
    while len(got) < len(want) and time.monotonic() < end:
        drain()
    time.sleep(2)  # the last totals line comes within a second
    filt.terminate()
    filt.wait()
    log.seek(0)
    output = log.read()
    lines = [json.loads(line) for line in output.splitlines() if line.startswith("{")]
    blocked = [line["hex"] for line in lines if "reasons" in line]
    totals = [line["totals"] for line in lines if "totals" in line][-1]
    dropped = [line for line in lines if "dropped" in line]
    hows = {}
    for _, how in sent:
        hows[how or "as flown"] = hows.get(how or "as flown", 0) + 1
    print(f"{len(frames)} frames, {len(sent)} datagrams {hows}; {len(want)} should pass")
    print(f"pidgin-filter: {totals}")

    fail = []
    if dropped:
        fail.append(f"datagrams dropped for backlog: {dropped}")
    if got != want:
        fail.append(f"forwarded {len(got)} datagrams, want {len(want)} pymavlink-sound positions, same bytes in order")
    if blocked != [d.hex() for d, _ in sent if not passes(d)]:
        fail.append(f"{len(blocked)} blocked lines do not match the {len(sent) - len(want)} datagrams that should not pass")
    if (totals["passed"], totals["blocked"]) != (len(want), len(sent) - len(want)):
        fail.append(f"totals {totals} do not add up to {len(want)} passed, {len(sent) - len(want)} blocked")
    for how, reason in [("latitude past 90", "out_of_range /payload/lat"), ("cut short", "bad_format /len")]:
        if totals["by_reason"].get(reason, 0) < hows.get(how, 0):
            fail.append(f"{hows[how]} datagrams {how}, {totals['by_reason'].get(reason, 0)} counted as {reason}")
    if fail:
        print(output[-2000:], file=sys.stderr)
        sys.exit("\n".join(fail))
    print("every datagram: pidgin-filter and pymavlink agree")


if __name__ == "__main__":
    main()
