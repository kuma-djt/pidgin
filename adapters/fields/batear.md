# batear field rules

Generated from the adapter's field table by `cargo test`; do not edit by hand.

Every source field, where it goes, and what its missing, null, empty and sentinel values mean. `unknown` becomes `{"$unknown": true}`, `absent` omits the primitive, `value` is carried as a real value, `quarantined` rejects the unit with a reason.

Public sources:

- [Batear mqtt_task.cpp: the gateway's detector status payload and the bridge's copy with mesh counters](https://github.com/batear-io/batear/blob/12fe25b0cd81971a6752101aa8b4ac65e4dd7160/main/mqtt_task.cpp#L583-L650)
- [Batear lora_crypto.h: the LoRa packet and lora_rms_to_db, the level as dBFS + 96](https://github.com/batear-io/batear/blob/12fe25b0cd81971a6752101aa8b4ac65e4dd7160/main/lora_crypto.h#L226-L234)
- [Batear audio_processor.h: 16 kHz, 1024-point FFT, 15.625 Hz a bin](https://github.com/batear-io/batear/blob/12fe25b0cd81971a6752101aa8b4ac65e4dd7160/main/audio_processor.h#L18-L20)

| Source field | Goes to | Meaning | Special values |
|---|---|---|---|
| `/drone_detected` | `detection.classes` | true on an alarm: the class label drone_detected, in taxonomy "Batear" | `false`: quarantined. an alarm that says no drone: the payload contradicts itself |
| `/event` | framing (rebuilt) | "alarm": the detector heard a drone | `heartbeat`: quarantined. telemetry: it repeats a standing alarm with no audio fields<br>`clear`: quarantined. the alarm ended: not a detection |
| `/detector_id` | `identity.native_id` | The detector's ID, 0 to 255. identity.entity_id and detection.sensor.id are batear:<ID> | none |
| `/rssi` | extensions | The gateway's received LoRa signal strength, dBm, to a whole dBm | none |
| `/snr` | extensions | The gateway's received LoRa signal-to-noise ratio, dB, to 0.1 dB | none |
| `/rms_db` | `detection.signal.level` | The Hann-windowed frame's RMS as dBFS + 96 (lora_rms_to_db), truncated to a whole dB: detection.signal.level is it minus 96, in dBFS, and the true level is up to 1 dB above | `0`: unknown. at or below -96 dBFS, or no signal: the byte's floor |
| `/f0_bin` | `detection.signal.frequency` | The FFT bin of the harmonic fundamental, 15.625 Hz a bin (16 kHz, 1024 points): detection.signal.center_freq_hz is the bin times 15.625. The search band is 180 to 2400 Hz | `0`: unknown. no fundamental found<br>`255`: unknown. the firmware clamps a higher bin to 255 |
| `/boot` | extensions | The detector's boot counter | none |
| `/seq` | extensions | The detector's packet counter | none |
| `/battery_v` | extensions | The detector's battery, volts, to 0.01 V | none |
| `/fw_version` | `detection.classifier` | The detector's firmware version, major.minor.patch: detection.classifier is Batear at this version | none |
| `/uptime_min` | extensions | The detector's uptime, minutes | none |
| `/free_heap_kb` | extensions | The detector's free heap, KiB | none |
| `/tx_fails` | extensions | The detector's failed transmissions | none |
| `/flags` | extensions | The detector's status flags | none |
| `/bridge` | extensions | The gateway that heard the packet | none |
| `/timestamp` | extensions | Seconds since the publisher booted: not a time of day, so time.observed_at is unknown | none |
| `/mesh_relayed` | extensions | On the bridge's own topic only: frames it relayed | `missing`: absent. the detector's topic carries no mesh counters |
| `/mesh_dups` | extensions | On the bridge's own topic only: copies of packets it had already taken | none |
| `/mesh_suppressed` | extensions | On the bridge's own topic only: relays it cancelled because another bridge relayed | none |
| `/mesh_rate_limited` | extensions | On the bridge's own topic only: relays its hourly budget dropped | none |
