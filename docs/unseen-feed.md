# A feed Pidgin has no adapter for

`pidgin-learn` reads a recording of a JSON feed it has never seen, works out which fields are the vehicle's position, speed and course, and saves the answer. `pidgin-tak --mapping` then puts that feed in TAK. There is no model in it: it tries every reading the fields allow and keeps the one the vehicle's own movement proves. Alpha: read [the limits](known-limits.md#feeds-with-no-adapter-pidgin-learn) first.

## 1. Record the feed

One line for each message, with the time it arrived:

```
{"received_at": {"s": 1797379200, "ns": 0}, "message": {"lat": 47.1, "lon": 8.5, ...}}
```

The vehicle has to move the whole time, a few hundred metres with a turn or two. Two or three minutes at a few messages a second is enough. [`ci/learn/record.py`](https://github.com/kuma-djt/pidgin/blob/main/ci/learn/record.py) records [mavlink2rest](https://github.com/mavlink/mavlink2rest)'s feed this way.

## 2. Work it out

```
pidgin-learn --name newdrone --tracks air --registry registry.json --context context.json --out newdrone recording.jsonl
```

You say what no check can show: the feed's name, what it tracks, and the marking its records carry, which is the context's.

It prints one page and saves it as `newdrone/report.md`. Every field is one of:

- **proven**: it held on messages kept aside, and no other reading of the feed did. Goes to TAK.
- **not proven**, with the reason. Goes to TAK as unknown.

[examples/unseen-feed/report.md](../examples/unseen-feed/report.md) is one such page. With the position proven, `newdrone/mapping.json` is saved beside it ([example](../examples/unseen-feed/mapping.json)). Without it there is nothing to run, and the page says why.

If several vehicles share the feed, name the field that tells them apart, as a JSON pointer: `--id /header/system_id`. If the page says two readings of a speed, a course or a time both fit, fly again with more turns, or save without it: `--leave-out space.course`.

## 3. Read the page, then start it

Nothing is sent until you start it. Try it on a few messages first, one JSON message to a file, with no `--send`, and look at what would go out:

```
pidgin-tak --mapping newdrone/mapping.json --registry registry.json --context context.json \
  --partner RUR --scheme RURITANIA --stale-after 60 messages/
```

Then live, one message to a datagram, with `--listen udp:<host:port>` and the `--send` flags from the [quickstart](quickstart.md).

Each message must have the shape the recording had. If the feed changes, the changed messages are set aside with the reason, not guessed at: record it again and run `pidgin-learn` again.
