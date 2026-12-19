"""Send a recorded flight to a UDP port the way a ground link does, several frames per datagram.

CI only. The flight dir holds one MAVLink frame per file, cut by pymavlink (ci/mavlink/fly.py).
Frames go out in order, packed 1, 2, 3, 4, 5, 1, 2, ... to a datagram, so pidgin-tak --listen
has to find every frame boundary itself; ci/tak_check.py then checks each unit it cut against
pymavlink's own frame.

    replay.py --flight DIR --to HOST:PORT
"""

import argparse
import itertools
import os
import socket
import time


def main():
    p = argparse.ArgumentParser()
    p.add_argument("--flight", required=True)
    p.add_argument("--to", required=True)
    a = p.parse_args()
    host, port = a.to.rsplit(":", 1)
    frames = [open(os.path.join(a.flight, n), "rb").read() for n in sorted(os.listdir(a.flight))]
    sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    at, datagrams = 0, 0
    for size in itertools.cycle(range(1, 6)):
        if at >= len(frames):
            break
        sock.sendto(b"".join(frames[at:at + size]), (host, int(port)))
        at, datagrams = at + size, datagrams + 1
        time.sleep(0.001)  # a ground link's pace, not a burst that overflows the socket buffer
    print(f"{len(frames)} frames in {datagrams} datagrams to {a.to}")


if __name__ == "__main__":
    main()
