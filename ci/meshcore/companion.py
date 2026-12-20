"""Play a MeshCore companion radio on a pseudo-terminal, for `pidgin-tak --listen serial:<port>`.

CI only. Writes the serial stream MeshCore's USB companion firmware writes, laid out from its
source at 0ec90837, not from Pidgin's reader: each frame is `>`, the length as two bytes
little-endian, then the frame (src/helpers/ArduinoSerialInterface.cpp, writeFrame); every packet
the radio hears goes out unasked as PUSH_CODE_LOG_RX_DATA, 0x88, then the SNR times 4, the
RSSI and the packet (examples/companion_radio/MyMesh.cpp, logRxRaw). Between them come bytes no
reader should take as a packet: boot text, the radio's other frames (PUSH_CODE_ADVERT 0x80 with a
key, PUSH_CODE_MSG_WAITING 0x83) and a `>` with no length a frame can have.

Prints the terminal's path on the first line, waits until `--wait` holds "listening" (the
reader has set the port to raw by then), writes the stream in uneven pieces, writes what a
reader must find to `--out` ({"packets": [hex, ...], "skipped": n}), prints "streamed", then
holds the terminal open until killed.

    companion.py --wait LOG --out JSON PACKET_FILE...
"""

import argparse
import json
import os
import struct
import time

# MAX_FRAME_SIZE in src/helpers/BaseSerialInterface.h: logRxRaw sends a packet only when it
# fits with its three leading bytes.
MAX_FRAME = 176


def frame(body):
    return b">" + struct.pack("<H", len(body)) + body


def main():
    p = argparse.ArgumentParser()
    p.add_argument("--wait", required=True)
    p.add_argument("--out", required=True)
    p.add_argument("packets", nargs="+")
    a = p.parse_args()
    packets = [open(f, "rb").read() for f in a.packets]
    packets = [x for x in packets if len(x) + 3 <= MAX_FRAME]
    noise = [b"ESP-ROM:esp32s3\r\nboot ok\r\n", frame(b"\x80" + bytes(range(32))), frame(b"\x83"), b">\x00\x00", b">\xff\x7f"]
    stream, skipped = b"", 0
    for i, packet in enumerate(packets):
        n = noise[i % len(noise)]
        stream += n + frame(bytes([0x88, (i * 4) & 0xFF, 0xA6]) + packet)
        skipped += len(n)

    master, slave = os.openpty()
    print(os.ttyname(slave), flush=True)
    while "listening" not in (open(a.wait).read() if os.path.exists(a.wait) else ""):
        time.sleep(0.2)
    at, size = 0, 1
    while at < len(stream):
        os.write(master, stream[at:at + size])
        at, size = at + size, size % 97 + 13
        time.sleep(0.002)
    with open(a.out, "w") as f:
        json.dump({"packets": [x.hex() for x in packets], "skipped": skipped}, f)
    print("streamed", flush=True)
    while True:
        time.sleep(60)


if __name__ == "__main__":
    main()
