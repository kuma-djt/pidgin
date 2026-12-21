# Carrying Pidgin output over Aster

[Aster](https://github.com/defenseunicorns/aster) (Defense Unicorns, Apache-2.0) is an offline-first data mesh. An application commits data to its local Aster node; the node signs it at the source, stores it, and hands it to other nodes whenever an authenticated contact exists, possibly hours later and through relays that cannot read it.

Pidgin and Aster do different jobs. Pidgin turns a feed into a target format (CoT, ZMeta) and decides what may be released. Aster moves bytes between nodes that are not always connected. So Pidgin needs **no Aster adapter**: an Aster Event's payload is opaque bytes (`bytes payload` in Aster's [`aster.proto`](https://github.com/defenseunicorns/aster/blob/fdaad17fb73081972b911ece97778e2d6ec0a3cf/proto/aster/application/v1alpha1/aster.proto)), and Aster never parses it. You publish what Pidgin wrote; the far node gets the same bytes.

## How Pidgin's output maps onto an Aster Event

| Event field | Value | Why |
|---|---|---|
| payload | The CoT event exactly as `pidgin-tak` wrote it, or the ZMeta event from `pidgin-zmeta` | Byte for byte what TAK or ZMeta would get directly |
| topic, scope | Whatever your mission grants, e.g. `pidgin.cot` in `mission/team-a` | Aster's authorization is per topic and scope |
| logical key | `cot/<record_id>` or `zmeta/<record_id>` | The record ID ties the Event back to Pidgin's report of that record |
| lifetime (`--ttl-ms`) | `--stale-after` × 1000 | Caps how long the Event lives on the mesh after you publish it. Aster counts this from publication and never reads the payload, so it does not track the CoT's own `stale` time: a record published late (replayed, or held up before publishing) can still arrive after its `stale`. The receiver's TAK client applies `stale` as usual |
| priority | `routine` | Raise it only if your mission says so |

Only sent records are published. Held, refused and quarantined records never leave Pidgin, as with every other target.

## Publish a feed

With an Aster agent running on the same machine and its client token in `$TOKEN`:

```sh
pidgin-tak --adapter ais --registry registry.json --context context.json --partner RUR --scheme RURITANIA \
    --stale-after 60 feed/ \
  | jq -r '.records[] | select(.result == "sent") | [.record_id, (.event | @base64)] | @tsv' \
  | while IFS=$'\t' read -r id event; do
      seq=$(printf %s "$event" | base64 -d \
        | asterctl --token-file "$TOKEN" --json publish --topic pidgin.cot --scope mission/team-a \
            --logical-key "cot/$id" --ttl-ms 60000 \
        | jq -r .result.operationSequence)
      asterctl --token-file "$TOKEN" publication-ack --sequence "$seq"
    done
```

`asterctl` keeps every publication in a local journal until it is acknowledged, and the journal holds eight, so acknowledge each one as above. Publishing works with no peer in reach; that is the point of Aster.

On the far node, subscribe to the same topic and scope (`asterctl subscribe`), then read the Events (`asterctl query`) and hand each payload to TAK or ZMeta as it is.

## What CI proves

The `aster` job (`ci/aster/prove.sh`, checked by `ci/aster_check.py`) builds Aster's node, agent and CLI at a pinned commit and runs two real nodes under one mission:

1. Every feed's CoT (ADS-B, AIS, CAT062, CoT, KLV, MAVLink, MeshCore) and ZMeta (ADS-B, AIS, CAT062, CoT, MAVLink, MeshCore) from the fixtures is published on node A while node B is not running. A must have had no authenticated contact when the last Event was committed.
2. Node B starts, subscribes, and must end up with exactly one Event per published record and no other, each with the same SHA-256 as what Pidgin wrote, signed by A's identity, with the priority and lifetime it was published with.
3. A is stopped and B restarted alone; the same check passes again from B's store.

These are the same bytes the `tak` and `zmeta` jobs prove TAK Server and ZMeta's validator accept, so what arrives over Aster is as good as what Pidgin sends directly.

## Limits

- Aster calls itself an evaluation-stage reference implementation, not a production-authorized system. Read its [security gates](https://github.com/defenseunicorns/aster/blob/fdaad17fb73081972b911ece97778e2d6ec0a3cf/docs/security.md) before planning a deployment.
- CI uses Aster's playground provisioning (`aster playground-init`): unprotected reference keys and the one topic and scope it grants (`mesh.messages` in `demo/playground`). A real mission provisions its own keys and grants.
- CI runs both nodes on one machine over loopback. It does not test relays, radio carriers (Aster also has Bluetooth), or a real network.
- The lifetime above does not enforce CoT freshness: it starts when the Event is published, not when the position was observed.
- `asterctl` limits a payload to 64 KiB; every Pidgin event is far smaller. Event lifetimes are honored on Linux.
- Pidgin does not link Aster or speak its API itself; `asterctl` does the publishing. If a one-command path from a live feed to Aster is wanted, that is the next step, not this one.
