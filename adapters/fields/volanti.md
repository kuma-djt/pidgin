# volanti field rules

Generated from the adapter's field table by `cargo test`; do not edit by hand.

Every source field, where it goes, and what its missing, null, empty and sentinel values mean. `unknown` becomes `{"$unknown": true}`, `absent` omits the primitive, `value` is carried as a real value, `quarantined` rejects the unit with a reason.

Public sources:

- [VolAnti lora_proto.h: the v0 peer alert beacon, byte by byte, and the parse verdicts](https://github.com/agamrossen/volanti/blob/70f59bea2e2dd080e441d55092b13d50f7c6311c/firmware/sentry_node/main/lora_proto.h)
- [VolAnti lora_proto.c: lora_crc16, lora_pkt_build and lora_pkt_parse](https://github.com/agamrossen/volanti/blob/70f59bea2e2dd080e441d55092b13d50f7c6311c/firmware/sentry_node/main/lora_proto.c)
- [VolAnti alert_ui.h: the alert tiers ALERT_TIER_V1, T2, T3 and T4](https://github.com/agamrossen/volanti/blob/70f59bea2e2dd080e441d55092b13d50f7c6311c/firmware/sentry_node/main/alert_ui.h#L95-L99)

| Source field | Goes to | Meaning | Special values |
|---|---|---|---|
| `/magic` | framing (rebuilt) | Bytes 0-1: 0x53 0x4E, "SN" | `other`: quarantined. not a VolAnti packet |
| `/crc` | framing (rebuilt) | Bytes 16-17: CRC16-CCITT (FALSE: polynomial 0x1021, init 0xFFFF) over bytes 0-15, little-endian | `does not match`: quarantined. corrupted on the air; the firmware drops it too |
| `/proto_ver` | framing (rebuilt) | Byte 2: 0, the only version defined | `other`: quarantined. a later layout, which v0 receivers drop |
| `/hop` | framing (rebuilt) | Byte 7: 0. No v0 unit relays | `other`: quarantined. relayed, or a fault: no VolAnti unit acts on it |
| `/flags` | framing (rebuilt) | Byte 3: 0 on an alert. Bit 0 TEST, bit 1 LINK REQUEST, bit 2 LINK REPLY | `bit 0 set`: quarantined. a drill: never shown as a drone<br>`bit 1 or 2 set`: quarantined. a link test between two units: it carries no alert<br>`bits 3 to 7 set`: quarantined. not defined in version 0 |
| `/device_id` | `identity.native_id` | Bytes 4-5: uint16, little-endian, the CRC16 of the unit's eFuse MAC, written N-%04X as the unit's screen shows it. identity.entity_id and detection.sensor.id are volanti:N-<ID> | none |
| `/seq` | extensions | Byte 6: the unit's alert counter, one more for each alert it raises, from 0 at every boot | none |
| `/tier` | `detection.classes` | Byte 8: the detector tier that raised the alert, 1 V1, 2 T2, 3 T3, 4 T4: the class label, in taxonomy "VolAnti alert tier" | `0, or 5 and over`: quarantined. no tier: not an alert |
| `/epoch` | extensions | Byte 9: the low byte of the unit's boot counter | `0`: value. also what an older unit sends, which has no boot counter |
| `/score_x100` | extensions | Bytes 10-11: uint16, little-endian, the tier's score at the decision, times 100. A detector score in the unit's own units, not a probability, so never a confidence | `0`: value. not reported, as an older unit sends it: never read as a score of 0 |
| `/thr1_milli` | extensions | Bytes 12-13: uint16, little-endian, the unit's tier V1 threshold in thousandths | `0`: value. not reported, as an older unit sends it |
| `/reserved` | extensions | Bytes 14-15: uint16, little-endian, 0 in version 0; carried as-is | none |
