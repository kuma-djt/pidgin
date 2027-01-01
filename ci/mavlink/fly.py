"""Fly ArduPilot's SITL copter and keep every MAVLink frame it sends, one file per frame.

CI only, like ci/tak_check.py: pymavlink (LGPL-3.0) is not a dependency of any crate, and the
ArduPilot SITL binary (GPL-3.0) is built in CI from a pinned commit, never committed. The flight
is fresh on every run: the feed is a real autopilot's output, not a fixture Pidgin was tested on.

    fly.py --sitl ARDUCOPTER --defaults COPTER.PARM --out DIR [--forward HOST:PORT] [--laps N]

Starts the copter at a fixed home, asks for every stream at 4 Hz and GLOBAL_POSITION_INT at
5 Hz, takes off in GUIDED
mode, flies to two waypoints, and records the raw bytes it receives. pymavlink then cuts that
stream into frames, each written as it arrived: Pidgin reads one frame per unit, and the
transport, not Pidgin, splits a stream. Every frame is kept, whatever its message, so Pidgin
has to account for each one.

--forward also sends each frame to a UDP port as it arrives, for a program that reads the drone
live (mavlink2rest, ci/learn/prove.sh). --laps N then flies N times round a rectangle, for a
flight with turns in it.
"""

import argparse
import os
import socket
import subprocess
import sys
import tempfile
import time

from pymavlink import mavutil
from pymavlink.dialects.v20 import common as mavlink2

HOME = (-35.363261, 149.165230, 584.0, 353.0)
WAYPOINTS = [(-35.36226, 149.16523, 30.0), (-35.36226, 149.16723, 40.0)]
LAP = [(-35.36326, 149.16723, 30.0), (-35.36326, 149.16523, 40.0), *WAYPOINTS]


def wait(mav, what, test, seconds):
    end = time.monotonic() + seconds
    while time.monotonic() < end:
        msg = mav.recv_match(blocking=True, timeout=1)
        if msg is not None and test(msg):
            return msg
    sys.exit(f"SITL: timed out waiting for {what}")


def command(mav, cmd, *params):
    params = list(params) + [0] * (7 - len(params))
    mav.mav.command_long_send(mav.target_system, mav.target_component, cmd, 0, *params)


def fly(mav, waypoints):
    mav.wait_heartbeat(timeout=60)
    # Every stream at 4 Hz, as a ground station asks for them, then positions at 5 Hz.
    mav.mav.request_data_stream_send(mav.target_system, mav.target_component, mavlink2.MAV_DATA_STREAM_ALL, 4, 1)
    command(mav, mavlink2.MAV_CMD_SET_MESSAGE_INTERVAL, mavlink2.MAVLINK_MSG_ID_GLOBAL_POSITION_INT, 200_000)
    wait(mav, "a 3D GPS fix", lambda m: m.get_type() == "GPS_RAW_INT" and m.fix_type >= 3, 120)
    mav.set_mode("GUIDED")
    # Pre-arm checks pass once the EKF has settled; keep asking until the copter arms.
    end = time.monotonic() + 120
    while not mav.motors_armed():
        if time.monotonic() > end:
            sys.exit("SITL: the copter never armed")
        command(mav, mavlink2.MAV_CMD_COMPONENT_ARM_DISARM, 1)
        wait(mav, "a heartbeat", lambda m: m.get_type() == "HEARTBEAT", 10)
    command(mav, mavlink2.MAV_CMD_NAV_TAKEOFF, 0, 0, 0, 0, 0, 0, 20)
    wait(mav, "20 m", lambda m: m.get_type() == "GLOBAL_POSITION_INT" and m.relative_alt > 18_000, 60)
    for lat, lon, alt in waypoints:
        mav.mav.set_position_target_global_int_send(
            0, mav.target_system, mav.target_component, mavlink2.MAV_FRAME_GLOBAL_RELATIVE_ALT_INT,
            0b0000_1111_1111_1000, int(lat * 1e7), int(lon * 1e7), alt, 0, 0, 0, 0, 0, 0, 0, 0)
        near = lambda m: (m.get_type() == "GLOBAL_POSITION_INT"
                          and abs(m.lat - lat * 1e7) < 300 and abs(m.lon - lon * 1e7) < 300)
        wait(mav, f"waypoint {lat}, {lon}", near, 120)


def split(raw, out):
    """Cut the recorded stream into frames with pymavlink's parser, one file per frame."""
    parser = mavlink2.MAVLink(None)
    parser.robust_parsing = True
    n = 0
    for msg in parser.parse_buffer(raw) or []:
        if msg.get_type() == "BAD_DATA":
            continue
        with open(os.path.join(out, f"frame-{n:05}.bin"), "wb") as f:
            f.write(bytes(msg.get_msgbuf()))
        n += 1
    return n


def main():
    p = argparse.ArgumentParser()
    p.add_argument("--sitl", required=True)
    p.add_argument("--defaults", required=True)
    p.add_argument("--out", required=True)
    p.add_argument("--forward")
    p.add_argument("--laps", type=int, default=0)
    a = p.parse_args()
    os.makedirs(a.out, exist_ok=True)
    work = tempfile.mkdtemp()
    raw_path = os.path.join(work, "flight.raw")
    home = ",".join(str(v) for v in HOME)
    sitl = subprocess.Popen(
        [os.path.realpath(a.sitl), "--model", "+", "--speedup", "1", "--home", home, "-w",
         "--defaults", os.path.realpath(a.defaults), "-I0"],
        cwd=work, stdout=open(os.path.join(work, "sitl.log"), "wb"), stderr=subprocess.STDOUT)
    try:
        mav = None
        for _ in range(30):
            try:
                mav = mavutil.mavlink_connection("tcp:127.0.0.1:5760", source_system=255)
                break
            except OSError:
                time.sleep(1)
        if mav is None:
            sys.exit("SITL: no MAVLink on tcp:5760")
        mav.setup_logfile_raw(raw_path)
        if a.forward:
            host, port = a.forward.rsplit(":", 1)
            sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
            mav.message_hooks.append(
                lambda _, msg: msg.get_type() != "BAD_DATA" and sock.sendto(msg.get_msgbuf(), (host, int(port))))
        fly(mav, WAYPOINTS + LAP * a.laps)
        mav.logfile_raw.close()
        mav.close()
    finally:
        sitl.terminate()
        sitl.wait()
    with open(raw_path, "rb") as f:
        n = split(f.read(), a.out)
    print(f"{n} frames from the flight in {a.out}")
    return 0 if n else 1


if __name__ == "__main__":
    sys.exit(main())
