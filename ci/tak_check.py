"""Read back what a real TAK Server relayed and check it against the sources.

CI only, like ci/check_schemas.py: the decoders here are not dependencies of any crate, and
none of them is Pidgin's. Each source is decoded by an outside decoder (pyais for AIS,
libasterix for ASTERIX CAT062, takproto for CoT, pymavlink for MAVLink, klvdata for MISB ST 0601
KLV, ci/meshcore/read.py with cryptography's Ed25519 for MeshCore advertisements,
ci/meshtastic/read.py with Meshtastic's own compiled schema for its MQTT messages, OpenDroneID's
own C decoder (ci/remoteid/read.c) for Remote ID message packs, ci/sapient/read.py with Dstl's
compiled SAPIENT schema, Apex validator and GeographicLib for SAPIENT, the JSON parser for readsb's
already-decoded JSON and Batear's status JSON, ci/cat048/read.py with libasterix and GeographicLib for ASTERIX CAT048,
ci/krakensdr/read.py from the Kraken App's row format for KrakenSDR, VolAnti's own
packet parser (ci/volanti/oracle.c) for VolAnti alerts) and each event TAK relayed
is decoded by takproto. Pidgin's own output is only used to look up which source record an event claims to be (its record ID).

    tak_check.py listen --out FILE --seconds N --host H --port P --server-name NAME --ca PEM --cert PEM --key PEM
    tak_check.py check --readback FILE --context FILE --geoid-dir DIR --sent ADAPTER=JSONL... --held ADAPTER=JSONL...

A line from a live feed (pidgin-tak --listen) carries the unit's bytes (`hex`) and the time it
arrived (`received_at`); the check decodes those bytes and uses that time.

The check fails (exit 1) unless, for every feed:
  C1 nothing disappears: records in (by the outside decoder) = sent + quarantined + held +
     refused, and every record sent is relayed by TAK exactly once;
  C2 TAK shows what the source said: identity (the uid is the UUID Python's uuid5 makes of the
     ID the source broadcasts, which <__pidgin> names; the callsign is the source's name for the
     track, or that ID), how the position was obtained (HOW), callsign, position, altitude, course, speed and time match
     the outside decode within the field's resolution, and what the source did not know or did
     not send, or gave against another reference, is named in <__pidgin>, never shown as a
     value. An MSL altitude, sent with the EGM96 geoid declared, keeps its MSL value in
     <__pidgin> and shows as hae = MSL + the geoid height GeographicLib's GeoidEval reads at
     that point from the grid in --geoid-dir;
  C3 markings hold: every event carries the record's marking, no held record reaches TAK, and
     no event or detail element appears that was not sent.
"""

import argparse
import importlib.util
import json
import math
import os
import re
import socket
import ssl
import struct
import subprocess
import sys
import time
import unicodedata
import uuid
import xml.etree.ElementTree as ET
from datetime import datetime, timedelta, timezone
from decimal import Decimal

import takproto
from pyais import decode as ais_decode
from asterix.base import Bits, RawDatablock
import asterix.generated as asterix_gen
from pymavlink.dialects.v20 import common as mavlink2
from klvdata import misb0601
from klvdata.klvparser import KLVParser

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "meshcore"))
import read as meshcore  # noqa: E402  (ci/meshcore/read.py)


UNKNOWN = 9999999.0
KNOT = 1852 / 3600
FOOT = 0.3048
# The namespace of a track's uid: uuid5(NAMESPACE, broadcast ID), made by Python's uuid here.
NAMESPACE = uuid.uuid5(uuid.NAMESPACE_URL, "https://github.com/kuma-djt/pidgin")
# Detail elements a TAK Server adds to what it relays.
SERVER_DETAIL = {"_flow-tags_"}
# How each source's position was obtained, as its own spec says, in MITRE CoTtypes.xml codes. A
# CoT source keeps its own. m-f (fused): ASTERIX CAT062 is the SDPS's multi-sensor system track;
# MAVLink common.xml calls GLOBAL_POSITION_INT "the filtered global position (e.g. fused GPS and
# accelerometers)". AIS messages 1-3 and 18 do not name the fixing device (message 5 does, apart),
# ADS-B and MISB ST 0601 do not name the navigation source, and a MeshCore or Meshtastic node's
# location may be typed in, and a Remote ID Location sends only an accuracy class, so those are h-g-i-g-o, what TAK Server writes for a message with no how
# (CommonUtil.saToCot). So is a detection's, reported or computed, and a CoT source's with none,
# which <__pidgin> names absent.
UNKNOWN_HOW = "h-g-i-g-o"
HOW = {"cat062": "m-f", "mavlink": "m-f"}  # every other feed: UNKNOWN_HOW
# What ci/feeds.sh declares for detections: they are of air objects, a sensor detects out to
# 2000 m (the length of a wedge or circle when a detection gives no range), and a wedge with no
# bearing error is 10 degrees wide.
DETECTION_TYPE = "a-u-A"
DETECTION_RANGE_M = 2000.0
DETECTION_FOV_DEG = 10.0
TAXONOMY = {"sapient": "BSI Flex 335 v2.0", "cat048": "ASTERIX CAT048", "krakensdr": None,
            "batear": "Batear", "batear-wired": "Batear", "volanti": "VolAnti alert tier"}


def listen(a):
    ctx = ssl.create_default_context(cafile=a.ca)
    ctx.load_cert_chain(a.cert, a.key)
    end = time.monotonic() + a.seconds
    with socket.create_connection((a.host, a.port)) as raw, ctx.wrap_socket(raw, server_hostname=a.server_name) as s:
        s.settimeout(1)
        with open(a.out, "wb") as out:
            print("listening", flush=True)
            while time.monotonic() < end:
                try:
                    chunk = s.recv(65536)
                except socket.timeout:
                    continue
                if not chunk:
                    break
                out.write(chunk)
                out.flush()


# --- outside decoders: one list of expected records per source unit, or None if unreadable


def expect(lat, lon, pos_tol, uid, hae=None, alt_state="absent", alt_tol=0.0, course=None, speed=None,
           tol=1e-9, time_ms=None, observed="present", callsign=None):
    return dict(uid=uid, lat=lat, lon=lon, pos_tol=pos_tol, hae=hae, alt_state=alt_state, alt_tol=alt_tol,
                course=course, speed=speed, tol=tol, time_ms=time_ms, observed=observed, callsign=callsign)


def decode_ais(raw, names):
    # `names` is each ship's name so far in the run, by MMSI: the latest type 5 or type 24 part A
    # message says it, a blank one clears it. Type 24 is only read for that, never a record.
    lines = [l for l in raw.decode("ascii").splitlines() if l.strip()]
    msg = ais_decode(*lines, error_if_checksum_invalid=True).asdict()
    if msg["msg_type"] == 5 or (msg["msg_type"], msg.get("partno")) == (24, 0):
        names[msg["mmsi"]] = msg["shipname"]
    if msg["msg_type"] == 24:
        return None
    lat, lon = msg.get("lat"), msg.get("lon")
    speed = msg.get("speed")
    course = msg.get("course")
    return [expect(lat, lon, 1 / 600000, f"ais:{msg['mmsi']}",
                   course=None if course in (None, 360.0) else course,
                   speed=None if speed in (None, 102.3, 102.2) else speed * KNOT,
                   tol=0.05 * KNOT, observed="unknown", callsign=names.get(msg["mmsi"]) or None)]


def decode_adsb(raw):
    # Decimals, so now - seen_pos is exact. readsb's README gives both in seconds; an
    # observation time finer than a nanosecond cannot be held, so it is unknown.
    doc = json.loads(raw, parse_float=Decimal)
    now = doc.get("now")
    out = []
    for a in doc["aircraft"]:
        alt = a.get("alt_geom", "missing")
        seen = a.get("seen_pos")
        number = lambda v: isinstance(v, (int, Decimal)) and not isinstance(v, bool)
        t = now - seen if number(now) and number(seen) else None
        time_ms = int(t * 1000) if t is not None and t >= 0 and (t * 10**9) % 1 == 0 else None
        out.append(expect(
            float(a["lat"]) if number(a.get("lat")) else None, float(a["lon"]) if number(a.get("lon")) else None,
            1e-9, f"adsb:{a.get('hex')}",
            hae=float(alt) * FOOT if number(alt) else None,
            alt_state="present" if number(alt) else ("unknown" if alt is None else "absent"),
            alt_tol=1e-6,
            course=float(a["track"]) if number(a.get("track")) else None,
            speed=float(a["gs"]) * KNOT if number(a.get("gs")) else None,
            time_ms=time_ms,
            observed="present" if time_ms is not None else "unknown",
            callsign=(a.get("flight") or "").rstrip() or None,
        ))
    return out


CAT062 = asterix_gen.Cat_062_1_21


def decode_cat062(raw):
    blocks = RawDatablock.parse(Bits.from_bytes(raw))
    if isinstance(blocks, ValueError) or len(blocks) != 1 or blocks[0].get_category() != 62:
        return None
    records = CAT062.cv_uap.parse(blocks[0].get_raw_records())
    if isinstance(records, ValueError):
        return None
    out = []
    for r in records:
        sid = r.get_item("010").variation
        trk = r.get_item("040")
        pos = r.get_item("105")
        alt = r.get_item("130")
        vel = r.get_item("185")
        q = lambda item, name, unit: item.variation.get_item(name).variation.content.as_quantity(unit)
        course = speed = None
        if vel is not None:
            vx, vy = q(vel, "VX", "m/s"), q(vel, "VY", "m/s")
            speed = math.hypot(vx, vy)
            course = math.degrees(math.atan2(vx, vy)) % 360 if (vx, vy) != (0, 0) else None
        out.append(expect(
            q(pos, "LAT", "°") if pos else None, q(pos, "LON", "°") if pos else None, 180 / 2**25,
            f"cat062:{sid.get_item('SAC').as_uint()}/{sid.get_item('SIC').as_uint()}/{trk.as_uint() if trk else None}",
            hae=alt.variation.content.as_quantity("ft") * FOOT if alt else None,
            alt_state="present" if alt else "absent", alt_tol=6.25 * FOOT / 2,
            course=course, speed=speed, tol=1e-6, observed="unknown",
        ))
    return out


def decode_cot(raw):
    ev = takproto.functions.xml2message(raw).cotEvent
    xml = ET.fromstring(raw)
    track = xml.find("detail/track")
    attr = lambda name: float(track.get(name)) if track is not None and track.get(name) else None
    hae = ev.hae if ev.hae != UNKNOWN else None
    detail = xml.find("detail")
    out = expect(ev.lat, ev.lon, 1e-9, ev.uid, hae=hae, alt_state="present" if hae is not None else "unknown",
                 alt_tol=1e-9, course=attr("course"), speed=attr("speed"), time_ms=ev.startTime)
    out["detail"] = sorted(c.tag for c in detail) if detail is not None else []
    out["send_ms"] = ev.sendTime
    out["how"] = ev.how or UNKNOWN_HOW
    out["how_absent"] = not ev.how
    return [out]


def decode_mavlink(raw, clocks):
    # One frame per unit. pymavlink reads MAVLink 1 and 2; Pidgin maps GLOBAL_POSITION_INT only,
    # and refuses a signed frame, so anything else must be quarantined. An unsigned SYSTEM_TIME
    # sets its sender's clock in `clocks` (a time of 0 drops it), for the positions after it in
    # the same run: their time is that UTC time plus the boot-clock milliseconds since.
    parser = mavlink2.MAVLink(None)
    msgs = parser.parse_buffer(raw) or []
    if len(msgs) != 1 or bytes(msgs[0].get_msgbuf()) != raw:
        return None
    m = msgs[0]
    sender = (m.get_srcSystem(), m.get_srcComponent())
    if m.get_header().incompat_flags:
        return None
    if m.get_type() == "SYSTEM_TIME":
        if m.time_unix_usec:
            clocks[sender] = (m.time_boot_ms, m.time_unix_usec)
        else:
            clocks.pop(sender, None)
        return None
    if m.get_type() != "GLOBAL_POSITION_INT":
        return None
    if abs(m.lat) > 900_000_000 or abs(m.lon) > 1_800_000_000 or 36_000 <= m.hdg < 65_535:
        return None
    moving = (m.vx, m.vy) != (0, 0)
    boot_ms, unix_us = clocks.get(sender, (None, None))
    time_ms = (unix_us + (m.time_boot_ms - boot_ms) * 1000) // 1000 if boot_ms is not None and m.time_boot_ms >= boot_ms else None
    out = expect(m.lat / 1e7, m.lon / 1e7, 1e-9, f"mavlink:{m.get_srcSystem()}", alt_state="msl", alt_tol=1e-9,
                 course=math.degrees(math.atan2(m.vy, m.vx)) % 360 if moving else None,
                 speed=math.hypot(m.vx, m.vy) / 100, tol=1e-6, time_ms=time_ms,
                 observed="present" if time_ms is not None else "unknown")
    out["msl"] = m.alt / 1000
    return [out]


KLV_KEY = bytes.fromhex("060e2b34020b01010e01030101000000")
KLV_FIXED = {2: 8, 13: 4, 14: 4, 15: 2, 75: 2, 79: 2, 80: 2}


def ber(n):
    if n < 128:
        return bytes([n])
    size = (n.bit_length() + 7) // 8
    return bytes([0x80 | size]) + n.to_bytes(size, "big")


def decode_klv(raw):
    # klvdata (MIT) splits the packet into items and maps each value. It checks neither the
    # checksum nor that the lengths add up, so both are checked here, by ST 0601's running sum
    # and by framing the items again. ST 0601 reserves the lowest value of latitude, longitude
    # and the velocities for "error", which klvdata cannot map, so that is read here too.
    packets = list(KLVParser(raw, 16))
    if len(packets) != 1 or packets[0][0] != KLV_KEY:
        return None
    items = list(KLVParser(packets[0][1], 1))
    body = b"".join(k + ber(len(v)) + v for k, v in items)
    if KLV_KEY + ber(len(body)) + body != raw:
        return None
    tags = {k[0]: v for k, v in items}
    if len(tags) != len(items) or items[-1][0] != b"\x01":
        return None
    if sum(b << (8 * ((i + 1) % 2)) for i, b in enumerate(raw[:-2])) & 0xFFFF != int.from_bytes(raw[-2:], "big"):
        return None
    # A packet's own security markings (MISB ST 0102) are never released under another marking.
    if 48 in tags or any(len(tags[t]) != n for t, n in KLV_FIXED.items() if t in tags):
        return None
    if 4 in tags:
        uid = "klv:tail:" + tags[4].decode()
    elif 3 in tags:
        uid = "klv:mission:" + tags[3].decode()
    else:
        return None  # one packet at a time: no platform identity
    if (13 in tags) != (14 in tags) or (79 in tags) != (80 in tags):
        return None
    error = lambda t: tags[t][0] == 0x80 and not any(tags[t][1:])
    lat = lon = None
    if 13 in tags:
        if error(13) != error(14):
            return None
        if not error(13):
            lat, lon = misb0601.SensorLatitude(tags[13]).value.value, misb0601.SensorLongitude(tags[14]).value.value
    course = speed = None
    if 79 in tags:
        if error(79) != error(80):
            return None
        if not error(79):
            n, e = misb0601.SensorNorthVelocity(tags[79]).value.value, misb0601.SensorEastVelocity(tags[80]).value.value
            speed = math.hypot(n, e)
            course = math.degrees(math.atan2(e, n)) % 360 if (n, e) != (0, 0) else None
    time_ms = None
    if 2 in tags:
        t = misb0601.PrecisionTimeStamp(tags[2]).value.value
        time_ms = (t - datetime(1970, 1, 1, tzinfo=timezone.utc)) // timedelta(milliseconds=1)
    alt_state, hae, msl = "absent", None, None
    if 75 in tags:
        alt_state, hae = "present", misb0601.SensorEllipsoidHeightConversion(tags[75]).value.value
    elif 15 in tags:
        alt_state, msl = "msl", misb0601.SensorTrueAltitude(tags[15]).value.value
    out = expect(lat, lon, 1e-9, uid, hae=hae, alt_state=alt_state, alt_tol=1e-6, course=course, speed=speed,
                 tol=1e-6, time_ms=time_ms, observed="present" if time_ms is not None else "unknown")
    out["msl"] = msl
    return [out]


def decode_meshcore(raw):
    # One packet per unit, read by ci/meshcore/read.py from MeshCore's documents, its signature
    # checked by cryptography's Ed25519. MeshCore gives no altitude, course or speed, and 0, 0
    # means no location set. The node's name is its callsign, unless XML 1.0 cannot hold it (a
    # control character, U+FFFE or U+FFFF).
    a = meshcore.advert(raw)
    if a is None:
        return None
    uid, name = f"meshcore:{a['public_key']}", a["name"]
    xml_safe = name and not any(unicodedata.category(c) == "Cc" or c in "\ufffe\uffff" for c in name)
    if a["lat"] is None or (a["lat"], a["lon"]) == (0, 0):
        return [expect(None, None, 0, uid, time_ms=a["timestamp"] * 1000)]
    return [expect(a["lat"] / 1e6, a["lon"] / 1e6, 1e-9, uid, time_ms=a["timestamp"] * 1000,
                   callsign=name if xml_safe else None)]


def decode_meshtastic(raw):
    # One MQTT payload per unit, read by ci/meshtastic/read.py with Meshtastic's own schema. The
    # time of the fix, or none: never the time the node sent it. Its altitude above the ellipsoid,
    # when it sends one, comes before the one above mean sea level.
    p = reader("meshtastic").position(raw)
    if p is None:
        return None
    alt_state = "present" if p["hae"] is not None else "msl" if p["msl"] is not None else "absent"
    out = expect(p["lat"], p["lon"], 1e-9, f"meshtastic:{p['node']}", hae=p["hae"], alt_state=alt_state,
                 course=p["course"], speed=p["speed"], tol=1e-9, time_ms=p["fix_ms"],
                 observed="unknown" if p["fix_ms"] is None else "present")
    out["msl"] = p["msl"]
    return [out]


def reader(feed):
    """ci/<feed>/read.py, loaded on first use, so other feeds' checks do not need what it imports."""
    name = f"{feed}_read"
    if name not in sys.modules:
        spec = importlib.util.spec_from_file_location(
            name, os.path.join(os.path.dirname(os.path.abspath(__file__)), feed, "read.py"))
        module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(module)
        sys.modules[name] = module
    return sys.modules[name]


def decode_sapient(raw, nodes):
    # Read by ci/sapient/read.py with Dstl's schema and validator; `nodes` is the node state so
    # far in the run. A detection with the target's position is a marker there; else, from a
    # known sensor, a wedge on a true bearing (as wide as twice its error, else the declared
    # width) or a circle at the range; else it is refused.
    d = reader("sapient").read(raw, nodes)
    if d is None:
        return None
    e = expect(None, None, 0, d["uid"], time_ms=d["time_ms"], alt_state="none")
    e.update(classes=d["classes"], refused=False, detection=d, time_ns=d["time_ns"])
    if d["target"]:
        lat, lon, alt, ref = d["target"]
        e.update(lat=lat, lon=lon, pos_tol=1e-9 if d["derived"] else 0.0, type=DETECTION_TYPE, derived=d["derived"])
        if alt is None:
            e["alt_state"] = "absent"
        elif ref == "HAE":
            e.update(alt_state="present", hae=alt)
        else:
            e.update(alt_state="msl", msl=alt)
        return [e]
    if not d["sensor"]:
        e["refused"] = True
        return [e]
    lat, lon, alt, ref = d["sensor"]
    e.update(lat=lat, lon=lon, pos_tol=0.0)
    if alt is not None and ref == "HAE":
        e.update(alt_state="present", hae=alt)
    b, length = d["bearing"], d["range"] if d["range"] is not None else DETECTION_RANGE_M
    if b and b["reference"] == "true":
        fov = DETECTION_FOV_DEG if b["error"] is None else 2 * b["error"]
        e.update(type="b-m-p-s-p-loc", sensor=(b["az"], fov, length), fov_declared=b["error"] is None)
    else:
        e.update(type="u-d-c-c", circle=length)
    return [e]


def decode_cat048(raw, sites):
    # Read by ci/cat048/read.py with libasterix; `sites` is the context's sensor_sites. A target
    # with a computed position is a marker there. A radar sends no bearing error, so a target with
    # a bearing but no range is a wedge from its site as wide as declared; with no site it is
    # refused, and so is a report of none.
    records = reader("cat048").read(raw, sites)
    if records is None:
        return None
    out = []
    for d in records:
        lat, lon = d["target"] or (None, None)
        e = expect(lat, lon, 1e-9, d.get("uid"), alt_state="absent" if d["msl"] is None else "msl", alt_tol=1e-6,
                   course=d["course"], speed=d["speed"], tol=1e-6, observed="unknown")
        e.update(msl=d["msl"], classes=d["classes"], refused=d["target"] is None, detection=d, type=DETECTION_TYPE,
                 derived=True)
        if d["target"] is None and d["sensor"] and d["bearing"] is not None:
            lat, lon, alt, ref = d["sensor"]
            e.update(lat=lat, lon=lon, pos_tol=0.0, refused=False, derived=False, type="b-m-p-s-p-loc",
                     sensor=(d["bearing"], DETECTION_FOV_DEG, DETECTION_RANGE_M), fov_declared=True,
                     alt_state={"MSL": "msl", "HAE": "present", None: "absent"}[ref if alt is not None else None],
                     msl=alt if ref == "MSL" else None, hae=alt if ref == "HAE" else None)
        out.append(e)
    return out


def decode_krakensdr(raw):
    # Each row read by ci/krakensdr/read.py from the Kraken App's row format. A row is drawn from
    # its station: a wedge on the true bearing (array bearing + station heading) when it has one,
    # else a circle; with no station position it is refused. A row that is not one is None.
    out = []
    for d in reader("krakensdr").read(raw):
        if d is None:
            out.append(None)
            continue
        e = expect(None, None, 0, d["uid"], time_ms=d["time_ms"], alt_state="none",
                   observed="present" if d["time_ms"] else "unknown")
        e.update(classes=[], refused=d["sensor"] is None, time_ns=d["time_ms"] and d["time_ms"] * 10**6, detection=d)
        if d["sensor"]:
            e.update(lat=d["sensor"][0], lon=d["sensor"][1], pos_tol=0.0)
            if d["az_true"] is None:
                e.update(type="u-d-c-c", circle=DETECTION_RANGE_M)
            else:
                e.update(type="b-m-p-s-p-loc", sensor=(d["az_true"], DETECTION_FOV_DEG, DETECTION_RANGE_M),
                         fov_declared=True, turned=True)
        out.append(e)
    return out


# Remote ID's ID types that name the drone, by their name in the entity ID.
REMOTEID_ID_TYPES = {1: "serial", 2: "caa", 3: "utm", 4: "session"}
HOUR_MS = 3_600_000


def decode_remoteid(raw, received_at):
    # One message pack per unit, read by OpenDroneID's own decoder: ci/remoteid/read.c, built
    # against the pinned opendroneid-core-c by ci/remoteid/fetch.sh, its path in PIDGIN_ODID_READ.
    # A pack is one drone at one moment: its identity is the first Basic ID of type 1 to 4 with an
    # ID, its position the Location. OpenDroneID's invalid values (0, 0; -1000 m; 361 degrees;
    # 255 m/s; timestamp 65535) are unknowns. The timestamp is tenths of a second after the hour;
    # the hour is the one nearest the time the pack arrived (the rule in adapters/fields/remoteid.md,
    # worked again here from that text).
    out = subprocess.run([os.environ["PIDGIN_ODID_READ"]], input=raw.hex() + "\n", capture_output=True,
                         text=True, check=True).stdout
    pack = json.loads(out)
    named = [b for b in pack.get("basic_ids", []) if b["id_type"] in REMOTEID_ID_TYPES and b["uas_id"] not in ("", "00" * 20)]
    loc = pack.get("location")
    if not pack["ok"] or loc is None or not named:
        return None
    uid = f"remoteid:{REMOTEID_ID_TYPES[named[0]['id_type']]}:{named[0]['uas_id']}"
    time_ms = None
    if loc["timestamp"] != 65535:
        now = ms(received_at)
        at = now - now % HOUR_MS + round(loc["timestamp"] * 10) * 100
        time_ms = min((at - HOUR_MS, at, at + HOUR_MS), key=lambda t: (abs(t - now), t))
    lat, lon = (None, None) if (loc["lat"], loc["lon"]) == (0, 0) else (loc["lat"], loc["lon"])
    known_alt = loc["altitude_geo"] != -1000
    return [expect(lat, lon, 1e-9, uid, hae=loc["altitude_geo"] if known_alt else None,
                   alt_state="present" if known_alt else "unknown", alt_tol=1e-9,
                   course=None if loc["direction"] == 361 else loc["direction"],
                   speed=None if loc["speed_horizontal"] == 255 else loc["speed_horizontal"], tol=1e-6,
                   time_ms=time_ms, observed="present" if time_ms is not None else "unknown")]


def at_site(uid, classes, sites, hz=None, dbfs=None):
    """An acoustic detection from a fixed sensor that hears no bearing or range: a circle at the
    sensor's declared site, as wide as the declared range, the unit's time unknown (neither
    feed sends one); with no declared site, refused. `hz` and `dbfs` are the pitch and loudness,
    None where the source does not give them."""
    site = sites.get(uid)
    e = expect(None, None, 0.0, uid, alt_state="none", observed="unknown")
    e.update(classes=classes, type="u-d-c-c", circle=DETECTION_RANGE_M, refused=site is None,
             detection={"modality": "acoustic", "target": None, "sensor": site, "hz": hz, "dbfs": dbfs})
    if site:
        e.update(lat=site["lat_deg"], lon=site["lon_deg"])
        alt = site.get("altitude")
        if alt and alt["reference"] == "HAE":
            e.update(alt_state="present", hae=alt["value_m"])
        elif alt:
            e.update(alt_state="sensor_msl", msl=alt["value_m"])
    return [e]


def decode_batear(raw, wired, sites):
    # Read by Python's json: only an alarm is a detection, and Pidgin quarantines the rest, like
    # a MAVLink frame with no position. The wired detector's harmonic score is its class
    # confidence (Batear eth_mqtt_task.cpp). Its pitch is an FFT bin of 16000 / 1024 Hz, 0 or
    # 255 for none; its loudness dBFS plus 120 wired, plus 96 from the LoRa gateway, 0 for none
    # (audio_processor.h, eth_mqtt_task.cpp, lora_crypto.h).
    d = json.loads(raw)
    if (d["drone_detected"] is not True) if wired else (d.get("event") != "alarm"):
        return None
    hz = None if d["f0_bin"] in (0, 255) else d["f0_bin"] * 16000 / 1024
    dbfs = None if d["rms_db"] == 0 else d["rms_db"] - (120 if wired else 96)
    return at_site(f"batear:{d['detector_id']}", [("drone_detected", d.get("confidence"))], sites, hz, dbfs)


VOLANTI_TIERS = ["V1", "T2", "T3", "T4"]


def decode_volanti(raw, sites):
    # Read by VolAnti's own lora_pkt_parse: ci/volanti/oracle.c, built against the pinned
    # firmware by ci/volanti/fetch.sh, its path in PIDGIN_VOLANTI_READ. Pidgin quarantines a
    # packet it refuses, a drill (TEST), a link test and a tier outside 1 to 4.
    out = subprocess.run([os.environ["PIDGIN_VOLANTI_READ"], "read"], input=raw.hex() + "\n",
                         capture_output=True, text=True, check=True).stdout
    p = json.loads(out)
    if p["verdict"] != 0 or p["flags"] & 0x07 or not 1 <= p["tier"] <= 4:
        return None
    return at_site(f"volanti:N-{p['device_id']:04X}", [(VOLANTI_TIERS[p["tier"] - 1], None)], sites)


DECODERS = {"adsb": decode_adsb, "cat062": decode_cat062, "cot": decode_cot, "klv": decode_klv,
            "meshcore": decode_meshcore, "meshtastic": decode_meshtastic, "krakensdr": decode_krakensdr}


def outside(adapter, unit, clocks, received_at, sites={}):
    """The unit's own bytes: from its file, or for a live feed (`--listen`) from its line.
    `clocks` is the MAVLink senders' clocks so far in the same run, read in line order (SAPIENT's
    node state and AIS ships' names are kept the same way); `received_at` is when the unit arrived, which dates a Remote
    ID timestamp; `sites` is the context's sensor_sites, where the operator says each radar or
    acoustic sensor is."""
    if adapter == "mavlink":
        decode = lambda raw: decode_mavlink(raw, clocks)
    elif adapter == "sapient":
        decode = lambda raw: decode_sapient(raw, clocks)
    elif adapter == "ais":
        decode = lambda raw: decode_ais(raw, clocks)
    elif adapter == "cat048":
        decode = lambda raw: decode_cat048(raw, sites)
    elif adapter in ("batear", "batear-wired"):
        decode = lambda raw: decode_batear(raw, adapter == "batear-wired", sites)
    elif adapter == "volanti":
        decode = lambda raw: decode_volanti(raw, sites)
    elif adapter == "remoteid":
        decode = lambda raw: decode_remoteid(raw, received_at)
    else:
        decode = DECODERS[adapter]
    try:
        if "hex" in unit:
            return decode(bytes.fromhex(unit["hex"]))
        with open(unit["input"], "rb") as f:
            return decode(f.read())
    except Exception:  # the outside decoder cannot read the unit: Pidgin must quarantine it whole
        return None


# --- the check


def geoid_height(lat, lon, geoid_dir):
    """EGM96 geoid height from GeographicLib's GeoidEval, bilinear on the 15-minute grid."""
    out = subprocess.run(["GeoidEval", "-d", geoid_dir, "-n", "egm96-15", "-l"], input=f"{lat!r} {lon!r}\n",
                         capture_output=True, text=True, check=True).stdout
    return float(out.split()[0])


def shown_as(adapter, exp):
    """The uid and callsign of the source's record at TAK. A CoT event keeps its own."""
    if adapter == "cot":
        return exp["uid"], exp["callsign"]
    return str(uuid.uuid5(NAMESPACE, exp["uid"])), exp["callsign"] or exp["uid"]


def ms(t):
    return t["s"] * 1000 + t["ns"] // 1_000_000


def check(a):
    fail = []
    with open(a.context) as f:
        ctx = json.load(f)
    marking = ctx["marking"]

    events = {}
    with open(a.readback, "rb") as f:
        stream = f.read()
    for xml in re.findall(rb"<event\b.*?</event>", stream, re.S):
        msg = takproto.functions.xml2message(xml)
        ev = msg.cotEvent
        if ev.type.startswith("t-x-"):
            continue  # TAK protocol control (ping, version), not data
        tags = ET.fromstring("<d>" + ev.detail.xmlDetail + "</d>")
        tag = tags.find("__pidgin")
        if tag is None:
            fail.append(f"C3 TAK relayed an event Pidgin did not send: uid {ev.uid}")
            continue
        # The same record in two source units has one record ID, and is sent once per unit.
        events.setdefault(tag.get("record_id"), []).append((ev, tag, ET.fromstring(xml)))

    counts = {}
    for kind, specs in (("sent", a.sent), ("held", a.held)):
        for spec in specs:
            adapter, path = spec.split("=", 1)
            c = counts.setdefault(f"{kind} {adapter}", {"in": 0, "sent": 0, "quarantined": 0, "held": 0, "refused": 0})
            clocks = {}
            with open(path) as f:
                for line in f:
                    unit = json.loads(line)
                    if "records" not in unit:
                        continue  # a live feed's count of dropped datagrams or skipped serial bytes
                    recs = unit["records"]
                    # A live feed stamps each unit with the time it arrived.
                    unit_ctx = {**ctx, "received_at": unit.get("received_at", ctx["received_at"])}
                    expected = outside(adapter, unit, clocks, unit_ctx["received_at"], ctx.get("sensor_sites", {}))
                    n = len(expected) if expected is not None else 1
                    c["in"] += n
                    whole = len(recs) == 1 and recs[0]["result"] == "quarantined"
                    if not whole and len(recs) != n:
                        fail.append(f"C1 {unit['input']}: outside decoder reads {n} records, Pidgin accounts for {len(recs)}")
                        continue
                    for i, r in enumerate(recs):
                        c[r["result"]] += n if whole else 1
                        if r["result"] != "quarantined" and not whole and (expected is None or expected[i] is None):
                            fail.append(f"C1 {unit['input']}#{i}: Pidgin {r['result']} a record the outside decoder cannot read")
                        if r["result"] in ("quarantined", "held", "refused") and not r.get("reasons"):
                            fail.append(f"C1 {unit['input']}#{i}: {r['result']} with no reason")
                        rid = r.get("record_id")
                        # A detection TAK cannot draw is refused, and only that one.
                        if expected and expected[i] and "refused" in expected[i] and r["result"] in ("sent", "refused") and \
                                (r["result"] == "refused") != expected[i]["refused"]:
                            fail.append(f"C1 {unit['input']}#{i}: Pidgin {r['result']} it; the source reading says "
                                        f"{'refused' if expected[i]['refused'] else 'sent'}")
                        if r["result"] != "sent":
                            if rid in events:
                                fail.append(f"C3 {unit['input']}#{i}: {r['result']} record {rid} reached TAK")
                            continue
                        if kind == "held":
                            fail.append(f"C3 {unit['input']}#{i}: the held run sent a record")
                        if not events.get(rid):
                            ev = takproto.functions.xml2message(r["event"].encode()).cotEvent
                            fail.append(f"C1 {unit['input']}#{i}: sent record {rid} did not reach TAK once per send "
                                        f"(uid {ev.uid}, start {ev.startTime} ms, unit {unit.get('hex', '')}; "
                                        f"its record ID is in the readback bytes {stream.count(rid.encode())} time(s))")
                            continue
                        fail += compare(f"{unit['input']}#{i}", adapter, expected[i], events[rid].pop(), marking, unit_ctx,
                                        a.geoid_dir)
    for rid, left in events.items():
        if left:
            fail.append(f"C3 TAK relayed record {rid} {len(left)} more time(s) than it was sent")

    print(json.dumps({"counts": counts, "failures": len(fail)}, indent=2))
    for f in fail:
        print("FAIL", f)
    return 1 if fail else 0


def compare(where, adapter, exp, relayed, marking, ctx, geoid_dir):
    ev, tag, xml = relayed
    out = []

    def near(name, got, want, tol):
        if want is None or got is None or abs(got - want) > tol:
            out.append(f"C2 {where}: {name} at TAK {got}, source {want} (tolerance {tol})")

    names = lambda attr: (tag.get(attr) or "").split()
    uid, callsign = shown_as(adapter, exp)
    entity = f"cot:{uid}" if adapter == "cot" else exp["uid"]
    if ev.uid != uid or tag.get("entity_id") != entity:
        out.append(f"C2 {where}: uid at TAK {ev.uid!r} and entity_id {tag.get('entity_id')!r}, source {uid!r} and {entity!r}")
    how, how_absent = exp.get("how", HOW.get(adapter, UNKNOWN_HOW)), exp.get("how_absent", False)
    if ev.how != how or how_absent != ("/event/@how" in names("absent")):
        out.append(f"C2 {where}: how at TAK {ev.how!r}, <__pidgin> absent {names('absent')}; "
                   f"source {how!r}, absent at the source: {how_absent}")
    near("lat", ev.lat, exp["lat"], exp["pos_tol"])
    near("lon", ev.lon, exp["lon"], exp["pos_tol"])
    if exp["alt_state"] == "present":
        near("hae", ev.hae, exp["hae"], exp["alt_tol"])
    elif exp["alt_state"] == "msl":
        # CoT's hae is above the ellipsoid: MSL + the declared geoid's height, the MSL value kept.
        # Drawn at a sensor, <display> names the sensor's MSL altitude instead.
        alt, display = tag.find("altitude"), tag.find("display")
        if "sensor" in exp and display is not None:
            got = (display.get("sensor_altitude_reference"), "EGM96", display.get("sensor_altitude_m"))
        else:
            got = (None, None, None) if alt is None else (alt.get("reference"), alt.get("geoid"), alt.get("value_m"))
        if got[:2] != ("MSL", "EGM96"):
            out.append(f"C2 {where}: MSL altitude at the source, <__pidgin> altitude "
                       f"{None if alt is None else alt.attrib}, display {None if display is None else display.attrib}")
        else:
            near("MSL altitude", float(got[2]), exp["msl"], exp["alt_tol"])
            # GeoidEval prints four decimals.
            near("hae", ev.hae, exp["msl"] + geoid_height(exp["lat"], exp["lon"], geoid_dir), 1e-3)
    elif exp["alt_state"] == "sensor_msl":
        # Drawn at a sensor whose site is declared above MSL: hae from the declared geoid, the
        # MSL value kept in <__pidgin><display>.
        display = tag.find("display")
        got = None if display is None else (display.get("sensor_altitude_m"), display.get("sensor_altitude_reference"))
        if got is None or got[1] != "MSL" or float(got[0]) != exp["msl"]:
            out.append(f"C2 {where}: sensor altitude {exp['msl']} MSL at the source, <__pidgin><display> {got}")
        near("hae", ev.hae, exp["msl"] + geoid_height(exp["lat"], exp["lon"], geoid_dir), 1e-3)
    elif exp["alt_state"] == "none":
        # Drawn at a sensor with no altitude above the ellipsoid.
        if ev.hae != UNKNOWN:
            out.append(f"C2 {where}: the sensor has no HAE altitude, TAK shows hae {ev.hae}")
    elif ev.hae != UNKNOWN or (adapter != "cot" and "/space/altitude" not in names(exp["alt_state"])):
        out.append(f"C2 {where}: altitude {exp['alt_state']} at the source, TAK shows hae {ev.hae} "
                   f"and <__pidgin> {exp['alt_state']}={tag.get(exp['alt_state'])!r}")
    track = xml.find("detail/track")
    for name in ("course", "speed"):
        got = track.get(name) if track is not None else None
        if exp[name] is None:
            if got is not None:
                out.append(f"C2 {where}: TAK shows {name} {got}; the source sent none")
        else:
            near(name, float(got) if got is not None else None, exp[name], exp["tol"])
    if exp["observed"] == "unknown":
        want = ms(ctx["received_at"])
        if "/time/observed_at" not in names(exp["observed"]):
            out.append(f"C2 {where}: source time is {exp['observed']} but <__pidgin> does not say so")
    else:
        want = exp["time_ms"]
    # TAK Server rewrites time to when it took the event and keeps start. Pidgin writes start
    # equal to time; a CoT source's own start goes back out as written.
    if want is not None and abs(ev.startTime - want) > 1:
        out.append(f"C2 {where}: start at TAK {ev.startTime} ms, source {want} ms")

    m = tag.find("marking")
    got = None if m is None else {k: m.get(k) for k in ("scheme", "level", "rel_to")}
    want = {"scheme": marking["scheme"], "level": marking["level"], "rel_to": " ".join(marking.get("rel_to", [])) or None}
    if got != want:
        out.append(f"C3 {where}: marking at TAK {got}, record marking {want}")
    if adapter != "cot":
        contact = xml.find("detail/contact")
        got = None if contact is None else contact.get("callsign")
        if got != callsign:
            out.append(f"C2 {where}: callsign at TAK {got!r}, source name {callsign!r}")
    if "detection" in exp:
        out += compare_detection(where, TAXONOMY[adapter], exp, ev, tag, xml)
    allowed = SERVER_DETAIL | {"__pidgin"} | (set(exp["detail"]) if adapter == "cot" else {"track", "contact"})
    if "detection" in exp:
        allowed |= {"remarks", "sensor", "shape"}
    extra = {c.tag for c in xml.find("detail")} - allowed
    if extra:
        out.append(f"C3 {where}: detail elements at TAK that were not sent: {sorted(extra)}")
    return out


def compare_detection(where, taxonomy, exp, ev, tag, xml):
    """A detection: its type, its wedge or circle, its classes and what it names."""
    out = []
    if ev.type != exp["type"]:
        out.append(f"C2 {where}: type at TAK {ev.type!r}, from the source {exp['type']!r}")
    derived = tag.find("position")
    if bool(exp.get("derived")) != (derived is not None and derived.get("derived") == "range_bearing_to_position"):
        out.append(f"C2 {where}: a computed position must be named in <__pidgin>, and only that: {exp.get('derived')}")
    sensor, ellipse, display = xml.find("detail/sensor"), xml.find("detail/shape/ellipse"), tag.find("display")
    got = None if sensor is None else tuple(float(sensor.get(k)) for k in ("azimuth", "fov", "range"))
    if got != exp.get("sensor"):
        out.append(f"C2 {where}: <sensor azimuth fov range> at TAK {got}, from the source {exp.get('sensor')}")
    got = None if ellipse is None else (float(ellipse.get("major")), float(ellipse.get("minor")), float(ellipse.get("angle")))
    want = None if exp.get("circle") is None else (exp["circle"], exp["circle"], 0.0)
    if got != want:
        out.append(f"C2 {where}: circle at TAK {got}, from the source {want}")
    if (exp.get("sensor") or exp.get("circle")) and (display is None or display.get("at") != "sensor"):
        out.append(f"C2 {where}: a wedge or circle must say in <__pidgin> that it is drawn from the sensor")
    declared = display is not None and display.get("fov") == "declared"
    if declared != exp.get("fov_declared", False):
        out.append(f"C2 {where}: <__pidgin> must say a wedge is as wide as declared, and only then: {declared}")
    turned = display is not None and display.get("azimuth") == "bearing+heading"
    if turned != exp.get("turned", False):
        out.append(f"C2 {where}: <__pidgin> must say a bearing was turned by the heading, and only then: {turned}")
    # CoT's time goes to the microsecond; a finer source time is given in <__pidgin><time>.
    t = tag.find("time")
    ns = exp.get("time_ns")
    if ns is not None and ns % 1000:
        whole, _, frac = (t.get("time") if t is not None else "").rstrip("Z").partition(".")
        got = None
        if whole:
            s = (datetime.strptime(whole, "%Y-%m-%dT%H:%M:%S").replace(tzinfo=timezone.utc)
                 - datetime(1970, 1, 1, tzinfo=timezone.utc)) // timedelta(seconds=1)
            got = s * 10**9 + int(frac.ljust(9, "0"))
        if got != ns:
            out.append(f"C2 {where}: a time finer than CoT's microsecond must be in <__pidgin><time>: {got}, source {ns}")
    elif t is not None:
        out.append(f"C2 {where}: <__pidgin><time> for a time CoT can show")
    remarks = xml.find("detail/remarks")
    got = [] if remarks is None else [c.rsplit(" ", 1) if not c.endswith(")") else [c, None]
                                       for c in remarks.text.split("; ")]
    want = [(f"{label} ({taxonomy})", c) for label, c in exp["classes"]]
    f32 = lambda x: struct.unpack("<f", struct.pack("<f", float(x)))[0]
    if len(got) != len(want) or any(g[0] != w[0] or (w[1] is None) != (g[1] is None) or (w[1] is not None and f32(g[1]) != f32(w[1]))
                                    for g, w in zip(got, want)):
        out.append(f"C2 {where}: classes at TAK {got}, from the source {want}")
    return out


def main():
    p = argparse.ArgumentParser()
    sub = p.add_subparsers(dest="cmd", required=True)
    l = sub.add_parser("listen")
    for name in ("out", "host", "server-name", "ca", "cert", "key"):
        l.add_argument(f"--{name}", required=True)
    l.add_argument("--port", type=int, required=True)
    l.add_argument("--seconds", type=float, required=True)
    c = sub.add_parser("check")
    c.add_argument("--readback", required=True)
    c.add_argument("--context", required=True)
    c.add_argument("--geoid-dir", required=True)
    c.add_argument("--sent", nargs="+", required=True)
    c.add_argument("--held", nargs="+", default=[])
    a = p.parse_args()
    if a.cmd == "listen":
        listen(a)
        return 0
    return check(a)


if __name__ == "__main__":
    sys.exit(main())
