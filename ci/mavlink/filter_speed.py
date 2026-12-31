"""How many MAVLink messages a second pidgin-filter keeps up with on the machine this runs on.

Python's standard library only, so it runs on a bare Raspberry Pi. From the repo root:

    python3 ci/mavlink/filter_speed.py --bin <path to pidgin-filter>

It sends frames to `pidgin-filter --listen --forward` over UDP on this machine, one to a
datagram, at a steady rate for a second, and counts what the filter says it passed. The rate
doubles until a message is lost, then settles between the last rate that held and the first that
did not; the rate found must hold again for 5 seconds, or a lower one is tried. It takes about a
minute. Two feeds, because they cost the filter different work:

- heartbeats: framing and checksum only, as for every message Pidgin does not map,
- positions: also read in full, every value checked.

A real drone's stream is a mix, so its limit lies between the two. The sender runs on the same
machine and takes some of its time, and past some rate it is the sender that cannot keep up; the
result then says "at least". The filter's queue of 1,024 can hide an excess of about 200 a second
over the 5 seconds, so read the result to no closer than that. Exits 1 if a feed does not hold --floor messages a second.
"""

import argparse
import json
import os
import platform
import socket
import subprocess
import sys
import tempfile
import time

LISTEN, FORWARD = 14570, 14571
FEEDS = {"heartbeats": "heartbeat-not-mapped.bin", "positions": "v2-climbing-north-east.bin"}
START, TOP = 4_000, 1_024_000


def machine():
    try:
        with open("/proc/device-tree/model") as f:
            return f.read().strip("\0\n")
    except OSError:
        pass
    try:
        with open("/proc/cpuinfo") as f:
            return next(line.split(":", 1)[1].strip() for line in f if line.startswith("model name"))
    except (OSError, StopIteration):
        return platform.processor() or "unknown"


class Filter:
    """One running pidgin-filter, and a socket that receives what it forwards."""

    def __init__(self, exe):
        self.out = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        self.out.bind(("127.0.0.1", FORWARD))
        self.log = tempfile.TemporaryFile("w+")
        self.proc = subprocess.Popen(
            [exe, "--adapter", "mavlink", "--registry", "spec/v0/examples/registry.fictional.json",
             "--context", "fixtures/adapters/context.json",
             "--listen", f"udp:127.0.0.1:{LISTEN}", "--forward", f"udp:127.0.0.1:{FORWARD}"],
            stdout=self.log, stderr=subprocess.DEVNULL)
        self.feed = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        self.passed = 0
        time.sleep(0.5)

    def counted(self, want):
        """Messages passed so far, once it is `want` or the totals have stopped changing for 2
        seconds (they are printed at most once a second)."""
        last, since = {"passed": 0, "blocked": 0}, time.monotonic()
        while last["passed"] != want and time.monotonic() - since < 2:
            time.sleep(0.1)
            if self.proc.poll() is not None:
                sys.exit(f"pidgin-filter stopped with exit code {self.proc.returncode}")
            self.log.seek(0)
            totals = [json.loads(line)["totals"] for line in self.log if line.startswith('{"totals"')]
            if totals and totals[-1] != last:
                last, since = totals[-1], time.monotonic()
        if last["blocked"]:
            sys.exit(f"pidgin-filter blocked sound messages: {last}")
        return last["passed"]

    def holds(self, frame, rate, seconds=1):
        """Send `frame` at `rate` a second. (Every one passed, the rate the sender reached.)"""
        want, sent, start = int(rate * seconds), 0, time.perf_counter()
        while sent < want:
            due = min(want, int((time.perf_counter() - start) * rate) + 1)
            for _ in range(due - sent):
                self.feed.sendto(frame, ("127.0.0.1", LISTEN))
            sent = due
            time.sleep(0.0005)
        reached = sent / (time.perf_counter() - start)
        passed = self.counted(self.passed + sent)
        new, self.passed = passed - self.passed, passed
        print(f"  {reached:9,.0f} a second: {new:,} of {sent:,} passed")
        return new == sent, reached


def limit(filt, frame):
    """The highest rate that held, and whether it was the sender that ran out first."""
    good, bad, rate = 0, None, START
    while bad is None and rate <= TOP:
        ok, reached = filt.holds(frame, rate)
        good, bad = (reached, None) if ok else (good, rate)
        if reached < rate * 0.9:
            break
        rate *= 2
    sender = bad is None
    for _ in range(0 if sender else 3):
        rate = (good + bad) / 2
        ok, reached = filt.holds(frame, rate)
        good, bad = (max(good, reached), bad) if ok else (good, rate)
    # One clean second can be luck, or the filter's queue of 1,024 hiding that it falls behind:
    # the rate must hold again, for longer.
    while good >= 100:
        ok, reached = filt.holds(frame, good, 5)
        if ok:
            return reached, sender
        good, sender = good * 0.75, False
    return 0, False


def main():
    p = argparse.ArgumentParser()
    p.add_argument("--bin", required=True)
    p.add_argument("--floor", type=int, default=0)
    a = p.parse_args()
    print(f"{machine()}, {os.cpu_count()} cores, {platform.system()} {platform.machine()}")
    results = {}
    for name, file in FEEDS.items():
        with open(f"fixtures/adapters/mavlink/in/{file}", "rb") as f:
            frame = f.read()
        print(f"{name}, {len(frame)} bytes each:")
        filt = Filter(a.bin)
        try:
            results[name] = limit(filt, frame)
        finally:
            filt.proc.kill()
            filt.proc.wait()
            filt.out.close()
    for name, (rate, sender) in results.items():
        print(f"{name}: {'at least ' if sender else ''}{rate:,.0f} messages a second with none lost")
    if any(rate < a.floor for rate, _ in results.values()):
        sys.exit(f"below {a.floor:,} messages a second")


if __name__ == "__main__":
    main()
