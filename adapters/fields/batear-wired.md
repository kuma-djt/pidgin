# batear-wired field rules

Generated from the adapter's field table by `cargo test`; do not edit by hand.

Every source field, where it goes, and what its missing, null, empty and sentinel values mean. `unknown` becomes `{"$unknown": true}`, `absent` omits the primitive, `value` is carried as a real value, `quarantined` rejects the unit with a reason.

Public sources:

- [Batear eth_mqtt_task.cpp: a wired detector's status payload, and rms_to_db, the level as dBFS + 120](https://github.com/batear-io/batear/blob/12fe25b0cd81971a6752101aa8b4ac65e4dd7160/main/eth_mqtt_task.cpp#L495-L642)
- [Batear http_api.cpp: GET /api/status](https://github.com/batear-io/batear/blob/12fe25b0cd81971a6752101aa8b4ac65e4dd7160/main/http_api.cpp#L140-L168)
- [Batear audio_processor.h: 16 kHz, 1024-point FFT, 15.625 Hz a bin](https://github.com/batear-io/batear/blob/12fe25b0cd81971a6752101aa8b4ac65e4dd7160/main/audio_processor.h#L18-L20)

| Source field | Goes to | Meaning | Special values |
|---|---|---|---|
| `/drone_detected` | `detection.classes` | true on an alarm: the class label drone_detected, in taxonomy "Batear" | `false`: quarantined. no drone: a clear, or the HTTP status between alarms |
| `/detector_id` | `identity.native_id` | The detector's ID, 0 to 255. identity.entity_id and detection.sensor.id are batear:<ID> | none |
| `/rms_db` | `detection.signal.level` | The Hann-windowed frame's RMS as dBFS + 120 (rms_to_db), truncated to a whole dB: detection.signal.level is it minus 120, in dBFS, and the true level is up to 1 dB above | `0`: unknown. at or below -120 dBFS, or no signal: the byte's floor |
| `/f0_bin` | `detection.signal.frequency` | The FFT bin of the harmonic fundamental, 15.625 Hz a bin (16 kHz, 1024 points): detection.signal.center_freq_hz is the bin times 15.625. The search band is 180 to 2400 Hz | `0`: unknown. no fundamental found<br>`255`: unknown. the firmware clamps a higher bin to 255 |
| `/seq` | extensions | The detector's publish counter | `missing`: absent. the HTTP status has none |
| `/confidence` | `detection.classes` | The harmonic detector's confidence at the alarm, 0 to 1, to 0.0001: the class's confidence. A heuristic of the harmonics' strength, not a calibrated probability | none |
| `/timestamp` | extensions | Seconds since the publisher booted: not a time of day, so time.observed_at is unknown | none |
| `/tf_used_mb` | extensions | On a detector with an SD recorder only: MiB of recordings | `missing`: absent. no recorder |
| `/tf_free_mb` | extensions | On a detector with an SD recorder only: MiB free on the card | none |
| `/tf_recording` | extensions | On a detector with an SD recorder only: whether it is recording now | none |
| `/last_recording` | extensions | On a detector with an SD recorder only: the latest recording's file name | none |
