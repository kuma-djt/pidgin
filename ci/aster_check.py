"""Carry Pidgin's output across a real Aster mesh and check it arrives unchanged.

CI only. Aster (github.com/defenseunicorns/aster) is a store-and-forward data mesh: it carries
any bytes as a source-signed Event and never reads them, so Pidgin needs no Aster adapter. This
check is the proof that Pidgin's CoT and ZMeta survive the trip.

    aster_check.py publish --asterctl BIN --port P --token-file F --journal FILE --out FILE
                           [--ttl-ms N] KIND=JSONL...
    aster_check.py verify  --port P --token-file F --published FILE [--wait SECONDS]

KIND is cot (pidgin-tak output) or zmeta (pidgin-zmeta output). Every sent record is published
on the publishing node while it has no contact with any peer, as one Event: the payload is the
exact bytes Pidgin wrote (the CoT event; the ZMeta event as compact JSON), the logical key is
KIND/record_id, routine priority, and the lifetime --ttl-ms. A record met again in another
input (same ID, same bytes) is published once.

The check fails (exit 1) unless:
  A1 publishing happened offline: the publishing node had no authenticated contact when the
     last Event was committed;
  A2 nothing disappears or doubles: the receiving node holds exactly one Event per published
     record and no other Event;
  A3 the bytes are unchanged: every payload's SHA-256 is the one published;
  A4 the source is the publisher: every Event names the publishing node's identity, and keeps
     the priority and lifetime it was published with.
"""

import argparse
import base64
import hashlib
import http.client
import json
import subprocess
import sys
import time

TOPIC = "mesh.messages"  # The only topic and scope `aster playground-init` grants.
SCOPE = "demo/playground"
SERVICE = "/aster.application.v1alpha1.AsterApplicationService/"


def rpc(port, token_file, method, body):
    token = open(token_file).read().strip()
    conn = http.client.HTTPConnection("127.0.0.1", port, timeout=10)
    try:
        conn.request("POST", SERVICE + method, json.dumps(body),
                     {"Authorization": "Bearer " + token, "Content-Type": "application/json"})
        resp = conn.getresponse()
        data = resp.read()
    finally:
        conn.close()
    if resp.status != 200:
        sys.exit(f"{method} on port {port}: HTTP {resp.status} {data[:200]!r}")
    return json.loads(data)


def payloads(kind, path):
    """(logical key, payload bytes) for every sent record of one Pidgin output file."""
    for line in open(path):
        for r in json.loads(line)["records"]:
            if r["result"] != "sent":
                continue
            event = r["event"] if kind == "cot" else json.dumps(r["event"], separators=(",", ":"))
            yield f"{kind}/{r['record_id']}", event.encode()


def publish(a):
    ctl = [a.asterctl, "--port", str(a.port), "--token-file", a.token_file, "--json"]
    journal = ["--journal", a.journal, "--client-id", "pidgin"]
    published = {}
    for spec in a.outputs:
        kind, path = spec.split("=", 1)
        if kind not in ("cot", "zmeta"):
            sys.exit(f"unknown kind {kind}: cot or zmeta")
        for key, payload in payloads(kind, path):
            digest = hashlib.sha256(payload).hexdigest()
            if key in published:
                # The same record from two inputs: its ID comes from its content.
                if published[key] != digest:
                    sys.exit(f"A2: the record ID in {key} names two different events")
                continue
            out = subprocess.run(ctl + ["publish", "--topic", TOPIC, "--scope", SCOPE, "--logical-key", key,
                                        "--ttl-ms", str(a.ttl_ms)] + journal,
                                 input=payload, capture_output=True, check=True)
            # The journal holds eight results; acknowledge each once it is committed.
            seq = json.loads(out.stdout)["result"]["operationSequence"]
            subprocess.run(ctl + ["publication-ack", "--sequence", seq] + journal, capture_output=True, check=True)
            published[key] = digest
    status = rpc(a.port, a.token_file, "GetStatus", {})
    contacts = status.get("authenticatedContacts", "0")
    if contacts != "0":
        sys.exit(f"A1: the publishing node had {contacts} authenticated contacts; this was not offline")
    record = {"publisher": status["identity"], "ttl_ms": str(a.ttl_ms), "events": published}
    json.dump(record, open(a.out, "w"), indent=1, sort_keys=True)
    print(f"published {len(published)} events offline")


def events(port, token_file):
    """Every Event on the node for the topic and scope, page by page."""
    found, after = [], "0"
    while True:
        page = rpc(port, token_file, "QueryEvents",
                   {"topic": TOPIC, "scope": SCOPE, "afterAcceptanceMarker": after, "limit": 256})
        found += page.get("events", [])
        after = page.get("scannedThrough", after)
        if not page.get("hasMore"):
            return found


def verify(a):
    want = json.load(open(a.published))
    publisher = want["publisher"]
    deadline = time.monotonic() + a.wait
    while len(got := events(a.port, a.token_file)) < len(want["events"]) and time.monotonic() < deadline:
        time.sleep(1)
    errors, seen = [], set()
    for e in got:
        key = base64.b64decode(e.get("logicalKey", "")).decode()
        if key not in want["events"]:
            errors.append(f"A2: {key or e['id']} was never published")
        elif key in seen:
            errors.append(f"A2: {key} arrived twice")
        elif hashlib.sha256(base64.b64decode(e.get("payload", ""))).hexdigest() != want["events"][key]:
            errors.append(f"A3: {key} arrived with different bytes")
        seen.add(key)
        if e["publisher"] != publisher:
            errors.append(f"A4: {key} names publisher {e['publisher']}, not {publisher}")
        if e.get("priority") != "PRIORITY_ROUTINE" or e.get("ttlMs") != want["ttl_ms"]:
            errors.append(f"A4: {key} has priority {e.get('priority')}, lifetime {e.get('ttlMs')}")
    errors += [f"A2: {k} never arrived" for k in sorted(set(want["events"]) - seen)]
    print("\n".join(errors) or f"{len(got)} events arrived unchanged from {publisher}")
    sys.exit(1 if errors else 0)


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = p.add_subparsers(dest="cmd", required=True)
    pub = sub.add_parser("publish")
    pub.add_argument("--asterctl", required=True)
    pub.add_argument("--journal", required=True)
    pub.add_argument("--out", required=True)
    pub.add_argument("--ttl-ms", type=int, default=3_600_000)
    pub.add_argument("outputs", nargs="+", metavar="KIND=JSONL")
    ver = sub.add_parser("verify")
    ver.add_argument("--published", required=True)
    ver.add_argument("--wait", type=float, default=60)
    for s in (pub, ver):
        s.add_argument("--port", type=int, required=True)
        s.add_argument("--token-file", required=True)
    a = p.parse_args()
    publish(a) if a.cmd == "publish" else verify(a)


if __name__ == "__main__":
    main()
