# krakensdr field rules

Generated from the adapter's field table by `cargo test`; do not edit by hand.

Every source field, where it goes, and what its missing, null, empty and sentinel values mean. `unknown` becomes `{"$unknown": true}`, `absent` omits the primitive, `value` is carried as a real value, `quarantined` rejects the unit with a reason.

Public sources:

- [krakensdr_doa: the Kraken App row (KrakenSDR Android App Output) in kraken_sdr_signal_processor.py](https://github.com/krakenrf/krakensdr_doa/blob/2e1c4e6a918f649f62c1b7a5c4c98a8b1bdc7e59/_sdr/_signal_processing/kraken_sdr_signal_processor.py#L752-L784)
- [krakensdr_doa: calculate_end_lat_lng, the bearing line drawn at heading + (360 - theta_0) from true north](https://github.com/krakenrf/krakensdr_doa/blob/2e1c4e6a918f649f62c1b7a5c4c98a8b1bdc7e59/_sdr/_signal_processing/kraken_sdr_signal_processor.py#L1232-L1246)
- [krakensdr_doa: update_location_and_timestamp, 0 for the position and heading with no GPS fix](https://github.com/krakenrf/krakensdr_doa/blob/2e1c4e6a918f649f62c1b7a5c4c98a8b1bdc7e59/_sdr/_signal_processing/kraken_sdr_signal_processor.py#L1053-L1073)

| Source field | Goes to | Meaning | Special values |
|---|---|---|---|
| `/*/timestamp` | `time.observed_at` | Integer milliseconds since the Unix epoch: the end of the data frame the bearing was measured on, by the receiver's clock | `0`: unknown. no time: never a frame at the epoch |
| `/*/doa` | `detection.bearing` | Degrees clockwise from the array's own front (360 - theta_0), the array offset already applied: a sensor bearing | `360 or more, or below 0`: value. the same direction as its remainder modulo 360, which detection.bearing gets; the value as written is kept to rebuild the row |
| `/*/confidence` | extensions | The DOA pseudo-spectrum's peak-to-average power ratio in dB (calculate_doa_papr): higher is a sharper bearing. Not a probability | none |
| `/*/power` | `detection.signal.level` | The highest bin of the channel's power spectrum in dB, uncalibrated: a relative level | `-100`: value. the floor KrakenSDR clamps to: the signal may be weaker |
| `/*/frequency` | `detection.signal.frequency` | The channel's centre frequency in Hz | `0 or below`: quarantined. not a frequency |
| `/*/antenna_arrangement` | extensions | ULA (linear), UCA (circular) or Custom. Only with UCA does the heading turn the bearing to true | none |
| `/*/latency` | extensions | Integer milliseconds the data frame took to capture | none |
| `/*/station_id` | `detection.sensor.id` | The station's name as its operator set it; KrakenSDR's default is NOCALL. Also provenance.originator, krakensdr:<id> | `empty`: unknown. no name set |
| `/*/latitude` | `detection.sensor.position` | The station's latitude in degrees, from its GPS or typed in by its operator (the row does not say which, so position_source is unknown). WGS 84, as GPS gives it | `0 with longitude 0`: unknown. KrakenSDR writes 0, 0 with no GPS fix or no location set: the position is unknown, never a point at 0, 0<br>`beyond 90`: quarantined. not a latitude |
| `/*/longitude` | `detection.sensor.position` | The station's longitude in degrees | `beyond 180`: quarantined. not a longitude |
| `/*/heading` | `detection.sensor.heading` | Degrees from true north the array's front faces: the GPS course while moving, or the operator's fixed heading. A UCA row carries it as detection.sensor.heading; any other row keeps it in extensions | `0`: unknown. KrakenSDR's starting heading, and its heading again when the GPS loses its fix: never read as north<br>`360 or more, or below 0`: quarantined. not a heading |
| `/*/gps_heading` | extensions | The heading again, reserved by KrakenSDR to tell a GPS heading from a compass heading; the same value today | none |
| `/*/location` | framing (rebuilt) | The text GPS | `other`: quarantined. the columns are not where the row format puts them |
| `/*/reserved/*` | framing (rebuilt) | Four reserved columns, each the text R | `other`: quarantined. the columns are not where the row format puts them |
| `/*/doa_spectrum` | extensions | The DOA pseudo-spectrum, one value per scan angle in dB above its minimum, as written (comma and space between values) | `missing`: absent. no values after the reserved columns |
