"""A stand-in for a TAK Server's TLS streaming port, for checking a built pidgin-tak where the
real TAK Server cannot run (the release builds for ARM64, macOS and Windows). CI only.

It takes one client with a client certificate, counts the events it receives, answers each
ping (t-x-c-t) with a pong (t-x-c-t-r) as TAK does, and between them writes other traffic to
the client, as a busy TAK Server relays other clients' events. When the client closes it
prints the number of events (pings left out) and exits.

    stand_in.py --port P --ca PEM --cert PEM --key PEM [--pong-delay SECONDS]

--pong-delay holds each pong back, as a busy or distant TAK Server does.
"""

import argparse
import re
import socket
import ssl
import time

CHATTER = b"<event version='2.0' uid='someone-else' type='a-f-G' how='m-g'/>" * 50
PONG = b"<event version='2.0' uid='takPong' type='t-x-c-t-r' how='h-g-i-g-o'/>"


def main():
    p = argparse.ArgumentParser()
    for name in ("ca", "cert", "key"):
        p.add_argument(f"--{name}", required=True)
    p.add_argument("--port", type=int, required=True)
    p.add_argument("--pong-delay", type=float, default=0)
    a = p.parse_args()
    ctx = ssl.create_default_context(ssl.Purpose.CLIENT_AUTH, cafile=a.ca)
    ctx.verify_mode = ssl.CERT_REQUIRED
    ctx.load_cert_chain(a.cert, a.key)
    with socket.create_server(("127.0.0.1", a.port)) as server:
        print("listening", flush=True)
        conn, _ = server.accept()
        with ctx.wrap_socket(conn, server_side=True) as s:
            stream, events = b"", 0
            while chunk := s.recv(65536):
                stream += chunk
                *done, stream = re.split(rb"(?<=</event>)", stream)
                for ev in done:
                    if b"type='t-x-c-t'" in ev:
                        time.sleep(a.pong_delay)
                        s.sendall(CHATTER + PONG)
                    else:
                        events += 1
                        s.sendall(CHATTER)
    print(f"{events} events", flush=True)


if __name__ == "__main__":
    main()
