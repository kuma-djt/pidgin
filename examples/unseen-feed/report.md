# unseen: what Pidgin worked out

Read 400 messages of one shape over 200 seconds: 133 seconds to work it out, the last 67 kept aside to test the answer.

**3 of 5 fields proven.**

- **Position: proven** on 134 messages kept aside. `/lat` is latitude and `/lon` longitude, in degrees. They move the way `/vn` and `/ve` as speeds north and east in m/s says: within 2.1% of the distance, half of the time.
- **Speed: proven** on 134 messages kept aside. From `/vn` and `/ve`, the speeds north and east in m/s.
- **Course: proven** on 134 messages kept aside. From `/vn` and `/ve`, the speeds north and east in m/s, from true north.
- **Altitude: not proven.** `/alt` in metres climbs with it, but the feed cannot show whether that is above sea level, the ground or the ellipsoid. Goes to TAK as unknown.
- **Time: not proven.** `/up_ms` counts time in ms, a time since some start. Goes to TAK as unknown.
- **No match found:** 2 other fields: `/battery`, `/vu`. Kept in the record, not shown in TAK.

**Whose track:** every message makes one track, named unseen. If the feed carries more than one vehicle, say which field tells them apart with `--id`.

**Held to what was seen:** `/mode`, `/msg`, `/unit` never changed. A message where one does is set aside, since it may be about something else.

**From you, not worked out:** it tracks air things, and every record carries the marking {"level":"OPEN","rel_to":["RUR"],"scheme":"RURITANIA"}.

**What this does not prove:** that the vehicle is really where the feed says, that every position is not off by the same amount, that the time is when it was measured and not when it was sent, whose vehicle it is, or that the feed will do the same tomorrow.

**Saved.** All 400 messages of this kind in the recording went through it. Nothing is sent until you start it. If the feed changes shape, the changed messages are set aside: run `pidgin-learn` again.
