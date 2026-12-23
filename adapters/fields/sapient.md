# sapient field rules

Generated from the adapter's field table by `cargo test`; do not edit by hand.

Every source field, where it goes, and what its missing, null, empty and sentinel values mean. `unknown` becomes `{"$unknown": true}`, `absent` omits the primitive, `value` is carried as a real value, `quarantined` rejects the unit with a reason.

Public sources:

- [BSI Flex 335 v2.0 SapientMessage (sapient_message.proto), Dstl SAPIENT-Proto-Files](https://github.com/dstl/SAPIENT-Proto-Files/blob/244a741c13bcee628f84944aef91e4a66854bd7d/bsi_flex_335_v2_0/sapient_message.proto)
- [BSI Flex 335 v2.0 DetectionReport, RangeBearing and Location (detection_report.proto, range_bearing.proto, location.proto)](https://github.com/dstl/SAPIENT-Proto-Files/blob/244a741c13bcee628f84944aef91e4a66854bd7d/bsi_flex_335_v2_0/detection_report.proto)
- [BSI Flex 335 v2.0 Registration (node types) and StatusReport (node location)](https://github.com/dstl/SAPIENT-Proto-Files/blob/244a741c13bcee628f84944aef91e4a66854bd7d/bsi_flex_335_v2_0/registration.proto)

| Source field | Goes to | Meaning | Special values |
|---|---|---|---|
| `/timestamp/seconds` | `time.observed_at` | int64, seconds since the Unix epoch (UTC) when the node sent the message. BSI Flex 335 gives a detection no time of its own; the time it was reported stands for it | `missing`: quarantined. the timestamp is mandatory<br>`below 0`: quarantined. before 1970 |
| `/timestamp/nanos` | `time.observed_at` | int32, nanoseconds into the second, 0 to 999999999 | `missing`: value. 0: protobuf does not write a zero |
| `/node_id` | `provenance.originator` | The sending node's UUID. provenance.originator is sapient:<node_id>; also detection.sensor.id, and the node whose registration and status give the modality and sensor position | `missing`: quarantined. the node ID is mandatory |
| `/destination_id` | extensions | The UUID of the node the message is for | none |
| `/additional_information` | extensions | Free text | none |
| `/detection_report/report_id` | extensions | The report's ULID (mandatory) | none |
| `/detection_report/object_id` | `identity.native_id` | The detected object's ULID: the same object across reports. identity.entity_id is sapient:<node_id>:<object_id> | `missing`: quarantined. the object ID is mandatory |
| `/detection_report/task_id` | extensions | The ULID of the task the node is running | none |
| `/detection_report/state` | extensions | A special case in effect, such as the object lost | none |
| `/detection_report/range_bearing/elevation` | `detection.elevation` | double, degrees above the node's horizon | `missing`: absent. not reported |
| `/detection_report/range_bearing/azimuth` | `detection.bearing` | double, degrees clockwise from the north its datum names, 0 up to 360 | `missing`: absent. no bearing: detection.bearing is absent<br>`below 0 or 360 and above`: quarantined. outside [0, 360) |
| `/detection_report/range_bearing/range` | `detection.range` | double, metres from the node to the object | `missing`: absent. no range |
| `/detection_report/range_bearing/elevation_error` | extensions | double, degrees; the error measure is not named | none |
| `/detection_report/range_bearing/azimuth_error` | `detection.bearing_error` | double, degrees. BSI Flex 335 does not say what measure of error, so detection.bearing.error.metric is unknown | `missing`: absent. not reported |
| `/detection_report/range_bearing/range_error` | `detection.range_error` | double, metres; the error measure is not named, so the metric is unknown | `missing`: absent. not reported |
| `/detection_report/range_bearing/coordinate_system` | framing (rebuilt) | The units: RANGE_BEARING_COORDINATE_SYSTEM_DEGREES_M, decimal degrees and metres | `missing`: quarantined. mandatory: the units are never assumed<br>`any other`: quarantined. radians and kilometres are not mapped yet; quarantined, never converted |
| `/detection_report/range_bearing/datum` | `detection.bearing` | The north the azimuth is from: TRUE true, MAGNETIC magnetic, GRID grid, PLATFORM the heading of the node's platform (detection.bearing.reference sensor) | `RANGE_BEARING_DATUM_UNSPECIFIED`: unknown. the north is not named: the reference is unknown<br>`missing`: quarantined. mandatory |
| `/detection_report/location/x` | `space.position` | double, longitude in decimal degrees (location.proto: x is normally longitude) | `missing`: quarantined. mandatory |
| `/detection_report/location/y` | `space.position` | double, latitude in decimal degrees | `missing`: quarantined. mandatory |
| `/detection_report/location/z` | `space.altitude` | double, metres above the WGS 84 ellipsoid (datum WGS84_E, HAE) or the geoid (WGS84_G, MSL) | `missing`: absent. not reported<br>`datum unspecified`: unknown. the altitude's reference is unknown |
| `/detection_report/location/x_error` | extensions | double, degrees; the error measure is not named | none |
| `/detection_report/location/y_error` | extensions | double, degrees; the error measure is not named | none |
| `/detection_report/location/z_error` | extensions | double, metres; the error measure is not named | none |
| `/detection_report/location/coordinate_system` | framing (rebuilt) | The units: LOCATION_COORDINATE_SYSTEM_LAT_LNG_DEG_M, decimal degrees and metres | `missing`: quarantined. mandatory<br>`any other`: quarantined. radians and UTM are not mapped yet; quarantined, never converted |
| `/detection_report/location/datum` | extensions | LOCATION_DATUM_WGS84_E or WGS84_G: both WGS 84 for the position; it names the altitude's reference | `missing`: quarantined. mandatory |
| `/detection_report/location/utm_zone` | extensions | The UTM zone, for a UTM location | none |
| `/detection_report/detection_confidence` | `uncertainty.confidence` | float, 0 to 1: that the detection is real | `missing`: absent. not reported |
| `/detection_report/track_info/*/type` | extensions | What the track information is, as the node's registration defines it | none |
| `/detection_report/track_info/*/value` | extensions | Its value | none |
| `/detection_report/track_info/*/error` | extensions | float, its error | none |
| `/detection_report/prediction_location/range_bearing/elevation` | extensions | Where the object will be: as range_bearing | none |
| `/detection_report/prediction_location/range_bearing/azimuth` | extensions | As range_bearing | none |
| `/detection_report/prediction_location/range_bearing/range` | extensions | As range_bearing | none |
| `/detection_report/prediction_location/range_bearing/elevation_error` | extensions | As range_bearing | none |
| `/detection_report/prediction_location/range_bearing/azimuth_error` | extensions | As range_bearing | none |
| `/detection_report/prediction_location/range_bearing/range_error` | extensions | As range_bearing | none |
| `/detection_report/prediction_location/range_bearing/coordinate_system` | extensions | As range_bearing | none |
| `/detection_report/prediction_location/range_bearing/datum` | extensions | As range_bearing | none |
| `/detection_report/prediction_location/location/x` | extensions | Where the object will be: as location | none |
| `/detection_report/prediction_location/location/y` | extensions | As location | none |
| `/detection_report/prediction_location/location/z` | extensions | As location | none |
| `/detection_report/prediction_location/location/x_error` | extensions | As location | none |
| `/detection_report/prediction_location/location/y_error` | extensions | As location | none |
| `/detection_report/prediction_location/location/z_error` | extensions | As location | none |
| `/detection_report/prediction_location/location/coordinate_system` | extensions | As location | none |
| `/detection_report/prediction_location/location/datum` | extensions | As location | none |
| `/detection_report/prediction_location/location/utm_zone` | extensions | As location | none |
| `/detection_report/prediction_location/predicted_timestamp/seconds` | extensions | When it will be there, as timestamp | none |
| `/detection_report/prediction_location/predicted_timestamp/nanos` | extensions | As timestamp | none |
| `/detection_report/object_info/*/type` | extensions | What the object information is | none |
| `/detection_report/object_info/*/value` | extensions | Its value | none |
| `/detection_report/object_info/*/error` | extensions | float, its error | none |
| `/detection_report/classification/*/type` | `detection.classes` | A class of the object, as BSI Flex 335 names it (Human, Vehicle, ...): detection.classes label, carried as written, with taxonomy BSI Flex 335 v2.0 | `missing`: quarantined. mandatory |
| `/detection_report/classification/*/confidence` | `detection.classes` | float, 0 to 1: that the object is of this class | `missing`: absent. not reported |
| `/detection_report/classification/*/sub_class/*/type` | extensions | A sub-class of the class | none |
| `/detection_report/classification/*/sub_class/*/confidence` | extensions | float, 0 to 1 | none |
| `/detection_report/classification/*/sub_class/*/level` | extensions | int32, 1 for a sub-class | none |
| `/detection_report/classification/*/sub_class/*/sub_class/*/type` | extensions | A sub-class of the sub-class | none |
| `/detection_report/classification/*/sub_class/*/sub_class/*/confidence` | extensions | float, 0 to 1 | none |
| `/detection_report/classification/*/sub_class/*/sub_class/*/level` | extensions | int32, 2 | none |
| `/detection_report/behaviour/*/type` | extensions | A behaviour of the object (loitering, ...) | none |
| `/detection_report/behaviour/*/confidence` | extensions | float, 0 to 1 | none |
| `/detection_report/associated_file/*/type` | extensions | The kind of a file about the object | none |
| `/detection_report/associated_file/*/url` | extensions | Where the file is | none |
| `/detection_report/signal/*/amplitude` | extensions | float, the signal's peak amplitude; the unit is not named | none |
| `/detection_report/signal/*/start_frequency` | extensions | float, the band's lowest frequency; the unit is not named | none |
| `/detection_report/signal/*/centre_frequency` | extensions | float, the band's centre frequency; the unit is not named | none |
| `/detection_report/signal/*/stop_frequency` | extensions | float, the band's highest frequency; the unit is not named | none |
| `/detection_report/signal/*/pulse_duration` | extensions | float, the pulse duration; the unit is not named | none |
| `/detection_report/associated_detection/*/timestamp/seconds` | extensions | Another detection of this object: as timestamp | none |
| `/detection_report/associated_detection/*/timestamp/nanos` | extensions | As timestamp | none |
| `/detection_report/associated_detection/*/node_id` | extensions | Its node's UUID | none |
| `/detection_report/associated_detection/*/object_id` | extensions | Its object's ULID | none |
| `/detection_report/associated_detection/*/association_type` | extensions | How it relates to this one | none |
| `/detection_report/derived_detection/*/timestamp/seconds` | extensions | A detection derived from this one: as timestamp | none |
| `/detection_report/derived_detection/*/timestamp/nanos` | extensions | As timestamp | none |
| `/detection_report/derived_detection/*/node_id` | extensions | Its node's UUID | none |
| `/detection_report/derived_detection/*/object_id` | extensions | Its object's ULID | none |
| `/detection_report/enu_velocity/east_rate` | extensions | double, east velocity; units in the node's registration | none |
| `/detection_report/enu_velocity/north_rate` | extensions | double, north velocity | none |
| `/detection_report/enu_velocity/up_rate` | extensions | double, up velocity | none |
| `/detection_report/enu_velocity/east_rate_error` | extensions | double, its error | none |
| `/detection_report/enu_velocity/north_rate_error` | extensions | double, its error | none |
| `/detection_report/enu_velocity/up_rate_error` | extensions | double, its error | none |
| `/detection_report/colour` | extensions | The object's colour | none |
| `/detection_report/id` | extensions | The object's own ID, such as an aircraft's tail number | none |
| `/registration` | framing (rebuilt) | Not a record: read before decoding as the node's type, which is the modality of its detections (RADAR radar, ACOUSTIC acoustic, PASSIVE_RF rf, CAMERA eo, SEISMIC seismic, the rest other) | `no registration yet`: unknown. detection.modality is unknown<br>`node types of two modalities`: unknown. detection.modality is unknown |
| `/status_report` | framing (rebuilt) | Not a record: read before decoding for node_location, in decimal degrees, which is detection.sensor.position, its source unknown (the node may have measured or been told it) | `no status report yet, or one with no location in decimal degrees`: absent. no sensor position: detection.sensor has only its id |
