"""Record mavlink2rest's JSON feed as `pidgin-learn` reads it, one message a line.

CI only, standard library only. mavlink2rest (the MAVLink project, MIT) republishes each MAVLink
message it hears as JSON on a WebSocket. Each line written is the message as it came and the time
it arrived: {"received_at": {"s": .., "ns": ..}, "message": {...}}.

    record.py --from HOST:PORT --out FILE      # until the feed closes or this is stopped
"""

import argparse
import base64
import json
import os
import signal
import socket
import struct
import sys
import time


def messages(host, port, path):
    """Each text message on a WebSocket (RFC 6455), unfragmented as mavlink2rest sends them."""
    sock = socket.create_connection((host, port), 5)
    sock.settimeout(None)
    key = base64.b64encode(os.urandom(16)).decode()
    sock.sendall(f"GET {path} HTTP/1.1\r\nHost: {host}:{port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n"
                 f"Sec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n".encode())
    f = sock.makefile("rb")
    if b" 101 " not in f.readline():
        sys.exit("mavlink2rest did not open a WebSocket")
    while f.readline() != b"\r\n":
        pass
    while len(head := f.read(2)) == 2:
        size = head[1] & 127
        if size >= 126:
            size = struct.unpack(*((">H", f.read(2)) if size == 126 else (">Q", f.read(8))))[0]
        data = f.read(size)
        if head[0] == 0x81:
            yield data


def main():
    p = argparse.ArgumentParser()
    p.add_argument("--from", dest="source", required=True)
    p.add_argument("--out", required=True)
    a = p.parse_args()
    host, port = a.source.rsplit(":", 1)
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(0))
    with open(a.out, "w") as out:
        for data in messages(host, int(port), "/ws/mavlink"):
            s, ns = divmod(time.time_ns(), 1_000_000_000)
            out.write(json.dumps({"received_at": {"s": s, "ns": ns}, "message": json.loads(data)}) + "\n")
            out.flush()


if __name__ == "__main__":
    main()
