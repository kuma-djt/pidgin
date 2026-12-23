/* Read Open Drone ID message packs with OpenDroneID's own decoder, for the CI checks.
 *
 * CI only, like ci/meshcore/read.py: built by ci/remoteid/fetch.sh against opendroneid-core-c at
 * the pinned commit (Apache-2.0), never a dependency of any crate. Reads one pack per line on
 * stdin, as hex, and writes one JSON line per pack:
 *
 *   {"ok": false}                       odid_message_process_pack refused it, or it is not
 *                                       exactly one whole pack
 *   {"ok": true, "basic_ids": [...], "location": {...} or null}
 *
 * Each Basic ID message is decoded on its own with decodeBasicIDMessage, in pack order, so two
 * of one ID type both show (the UAS_Data slots keep only the last). Location values are
 * OpenDroneID's decoded floats, its invalid values left as it gives them (361 degrees, 255 m/s,
 * -1000 m, timestamp 65535, latitude and longitude 0).
 */
#include <stdio.h>
#include <string.h>

#include "opendroneid.h"

static void id_json(const ODID_BasicID_data *b) {
    printf("{\"id_type\": %d, \"ua_type\": %d, \"uas_id\": \"", b->IDType, b->UAType);
    if (b->IDType == ODID_IDTYPE_SERIAL_NUMBER || b->IDType == ODID_IDTYPE_CAA_REGISTRATION_ID) {
        for (const unsigned char *c = (const unsigned char *) b->UASID; *c; c++)
            printf(*c == '"' || *c == '\\' ? "\\%c" : (*c < 0x20 || *c > 0x7e) ? "\\u%04x" : "%c", *c);
    } else {
        for (int i = 0; i < ODID_ID_SIZE; i++)
            printf("%02x", (unsigned char) b->UASID[i]);
    }
    printf("\"}");
}

int main(void) {
    static char line[2 * sizeof(ODID_MessagePack_encoded) + 64];
    while (fgets(line, sizeof line, stdin)) {
        uint8_t raw[sizeof(ODID_MessagePack_encoded)];
        size_t len = 0;
        unsigned byte;
        for (const char *h = line; len < sizeof raw && sscanf(h, "%2x", &byte) == 1; h += 2)
            raw[len++] = (uint8_t) byte;
        ODID_UAS_Data uas;
        if (len == 0 || decodeMessageType(raw[0]) != ODID_MESSAGETYPE_PACKED ||
            odid_message_process_pack(&uas, raw, len) != (int) len) {
            printf("{\"ok\": false}\n");
            continue;
        }
        const ODID_MessagePack_encoded *pack = (const ODID_MessagePack_encoded *) raw;
        printf("{\"ok\": true, \"basic_ids\": [");
        int n = 0;
        for (int i = 0; i < pack->MsgPackSize; i++) {
            ODID_BasicID_data b;
            if (decodeMessageType(pack->Messages[i].rawData[0]) != ODID_MESSAGETYPE_BASIC_ID ||
                decodeBasicIDMessage(&b, (const ODID_BasicID_encoded *) pack->Messages[i].rawData) != ODID_SUCCESS)
                continue;
            if (n++)
                printf(", ");
            id_json(&b);
        }
        printf("], \"location\": ");
        if (!uas.LocationValid) {
            printf("null}\n");
            continue;
        }
        const ODID_Location_data *l = &uas.Location;
        printf("{\"status\": %d, \"direction\": %.9g, \"speed_horizontal\": %.9g, \"speed_vertical\": %.9g, "
               "\"lat\": %.10f, \"lon\": %.10f, \"altitude_baro\": %.9g, \"altitude_geo\": %.9g, \"height\": %.9g, "
               "\"timestamp\": %.9g}}\n",
               l->Status, l->Direction, l->SpeedHorizontal, l->SpeedVertical, l->Latitude, l->Longitude,
               l->AltitudeBaro, l->AltitudeGeo, l->Height, l->TimeStamp);
    }
    return 0;
}
