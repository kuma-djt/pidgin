"""Read KrakenSDR DOA rows for the TAK and ZMeta checks, from krakensdr_doa's row format.

CI only. KrakenSDR's code is GPL-3.0, so nothing of it runs here: this reads the columns its
Kraken App writer lays out (kraken_sdr_signal_processor.py at 2e1c4e6), worked again from that
format and the rules in adapters/fields/krakensdr.md, so it is a second reading, not Pidgin's.
ci/zmeta_check.py also runs ZMeta's own Kraken adapter on every row.

read(raw) gives one entry per line: a dict for a row, or None for a line that is not one, a
blank line or one that is not UTF-8 included (Pidgin must quarantine that line alone).
"""

import math

GPS, RESERVED = "GPS", "R"


def hz(freq):
    return str(int(freq)) if freq == int(freq) else repr(freq)


def row(line):
    body = line[:-1] if line.endswith("\n") else line
    body = body[:-1] if body.endswith(" ") else body
    cols = [c[1:] if i and c.startswith(" ") else c for i, c in enumerate(body.split(","))]
    if len(cols) < 17 or cols[12] != GPS or cols[13:17] != [RESERVED] * 4:
        return None
    try:
        ms, latency = int(cols[0]), int(cols[6])
        doa, conf, power, freq, lat, lon, heading, gps_heading = (
            float(cols[k]) for k in (1, 2, 3, 4, 8, 9, 10, 11))
    except ValueError:
        return None
    nums = (doa, conf, power, freq, lat, lon, heading, gps_heading)
    if ms < 0 or not all(math.isfinite(v) for v in nums) or freq <= 0 or abs(lat) > 90 or abs(lon) > 180 \
            or not 0 <= heading < 360:
        return None
    station = cols[7]
    name = station or "unknown"
    # 0, 0 is no fix; a heading of 0 is one KrakenSDR never had. Only a circular array's bearing
    # points one way round the station, so only its heading turns the bearing to true.
    sensor = None if (lat, lon) == (0.0, 0.0) else (lat, lon)
    heading_true = heading if cols[5] == "UCA" and heading != 0.0 else None
    return {
        "uid": f"krakensdr:{name}:{hz(freq)}",
        "station": station or None,
        "time_ms": ms or None,
        "cols": cols,
        "bearing_sensor": doa % 360.0,
        "heading_true": heading_true,
        "az_true": None if heading_true is None else (doa % 360.0 + heading_true) % 360.0,
        "sensor": sensor,
        "freq": freq,
        "power": power,
    }


def read(raw):
    # Rows are cut at each newline byte, so a row that is not UTF-8 is unreadable alone.
    lines = raw.split(b"\n")
    lines = [l + b"\n" for l in lines[:-1]] + ([lines[-1]] if lines[-1] else [])
    if not lines:
        raise ValueError("no rows")
    out = []
    for l in lines:
        try:
            out.append(row(l.decode("utf-8")))
        except UnicodeDecodeError:
            out.append(None)
    return out
