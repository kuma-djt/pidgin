/* Write the Remote ID adapter's synthetic fixtures with OpenDroneID's own encoder.
 *
 * Not part of any crate and not run by CI: run it by hand to regenerate the fixtures, then review
 * the diff. Every message comes from opendroneid-core-c's encoders (Apache-2.0, an implementation
 * written independently of Pidgin's adapter), from fictional values; the broken packs are good
 * packs with bytes changed after encoding, as noted at each.
 *
 *   ci/remoteid/fetch.sh <dir>          # clones the pinned library and builds ci/remoteid/read.c
 *   cc -std=c11 -O2 -I<dir>/libopendroneid ci/remoteid/fixtures.c <dir>/libopendroneid/opendroneid.c \
 *      -lm -o <dir>/fixtures && <dir>/fixtures fixtures/adapters/remoteid/in
 *
 * The fixtures' context receives each pack 1.5 s after a full hour (fixtures/adapters/context.json),
 * so a timestamp of 1.0 s is in that hour and 3599.0 s is in the hour before.
 */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "opendroneid.h"

static const char *dir;

static void fail(const char *what) {
    fprintf(stderr, "fixtures: %s\n", what);
    exit(1);
}

static void write_file(const char *name, const uint8_t *bytes, size_t len) {
    char path[512];
    snprintf(path, sizeof path, "%s/%s", dir, name);
    FILE *f = fopen(path, "wb");
    if (!f || fwrite(bytes, 1, len, f) != len || fclose(f) != 0)
        fail(path);
}

/* The messages of one pack, appended in order. */
typedef struct {
    ODID_MessagePack_data data;
} Pack;

static void start(Pack *p) {
    odid_initMessagePackData(&p->data);
    p->data.MsgPackSize = 0;
}

static uint8_t *next(Pack *p) {
    if (p->data.MsgPackSize >= ODID_PACK_MAX_MESSAGES)
        fail("pack full");
    return p->data.Messages[p->data.MsgPackSize++].rawData;
}

static void basic_id(Pack *p, ODID_idtype_t type, ODID_uatype_t ua, const char *id, size_t len) {
    ODID_BasicID_data d;
    odid_initBasicIDData(&d);
    d.IDType = type;
    d.UAType = ua;
    memcpy(d.UASID, id, len);
    if (encodeBasicIDMessage((ODID_BasicID_encoded *) next(p), &d) != ODID_SUCCESS)
        fail("basic id");
}

static ODID_Location_data location(void) {
    ODID_Location_data d;
    odid_initLocationData(&d);
    d.Status = ODID_STATUS_AIRBORNE;
    d.Direction = 215;
    d.SpeedHorizontal = 12.25f;
    d.SpeedVertical = 1.5f;
    d.Latitude = -35.363261;
    d.Longitude = 149.16523;
    d.AltitudeBaro = 598.5f;
    d.AltitudeGeo = 620.5f;
    d.HeightType = ODID_HEIGHT_REF_OVER_TAKEOFF;
    d.Height = 20;
    d.HorizAccuracy = ODID_HOR_ACC_3_METER;
    d.VertAccuracy = ODID_VER_ACC_3_METER;
    d.BaroAccuracy = ODID_VER_ACC_10_METER;
    d.SpeedAccuracy = ODID_SPEED_ACC_1_METERS_PER_SECOND;
    d.TSAccuracy = ODID_TIME_ACC_0_2_SECOND;
    d.TimeStamp = 1.0f;
    return d;
}

static void add_location(Pack *p, const ODID_Location_data *d) {
    if (encodeLocationMessage((ODID_Location_encoded *) next(p), d) != ODID_SUCCESS)
        fail("location");
}

static void self_id(Pack *p, const char *text) {
    ODID_SelfID_data d;
    odid_initSelfIDData(&d);
    d.DescType = ODID_DESC_TYPE_TEXT;
    strncpy(d.Desc, text, ODID_STR_SIZE);
    if (encodeSelfIDMessage((ODID_SelfID_encoded *) next(p), &d) != ODID_SUCCESS)
        fail("self id");
}

static void system_msg(Pack *p) {
    ODID_System_data d;
    odid_initSystemData(&d);
    d.OperatorLocationType = ODID_OPERATOR_LOCATION_TYPE_TAKEOFF;
    d.ClassificationType = ODID_CLASSIFICATION_TYPE_EU;
    d.OperatorLatitude = -35.3633;
    d.OperatorLongitude = 149.1651;
    d.AreaCount = 1;
    d.AreaRadius = 0;
    d.AreaCeiling = -1000;
    d.AreaFloor = -1000;
    d.CategoryEU = ODID_CATEGORY_EU_OPEN;
    d.ClassEU = ODID_CLASS_EU_CLASS_1;
    d.OperatorAltitudeGeo = 600;
    d.Timestamp = 249436801; /* 2026-11-26T01:00:01Z, counted from 2019-01-01 */
    if (encodeSystemMessage((ODID_System_encoded *) next(p), &d) != ODID_SUCCESS)
        fail("system");
}

static void operator_id(Pack *p, const char *id) {
    ODID_OperatorID_data d;
    odid_initOperatorIDData(&d);
    d.OperatorIdType = ODID_OPERATOR_ID;
    strncpy(d.OperatorId, id, ODID_ID_SIZE);
    if (encodeOperatorIDMessage((ODID_OperatorID_encoded *) next(p), &d) != ODID_SUCCESS)
        fail("operator id");
}

static void auth_page0(Pack *p) {
    ODID_Auth_data d;
    odid_initAuthData(&d);
    d.AuthType = ODID_AUTH_UAS_ID_SIGNATURE;
    d.DataPage = 0;
    d.LastPageIndex = 0;
    d.Length = 17;
    d.Timestamp = 249436801;
    for (int i = 0; i < 17; i++)
        d.AuthData[i] = (uint8_t) (0xA0 + i);
    if (encodeAuthMessage((ODID_Auth_encoded *) next(p), &d) != ODID_SUCCESS)
        fail("auth");
}

/* Encode the pack and write it, then return its bytes for the broken variants. */
static size_t finish(Pack *p, uint8_t *out, const char *name) {
    ODID_MessagePack_encoded enc;
    if (encodeMessagePack(&enc, &p->data) != ODID_SUCCESS)
        fail(name);
    size_t len = 3 + ODID_MESSAGE_SIZE * (size_t) p->data.MsgPackSize;
    memcpy(out, &enc, len);
    if (name)
        write_file(name, out, len);
    return len;
}

static const char SERIAL[] = "1596F3ABC0000001";
static const char CAA[] = "RUR-OP-0042";
static const char SESSION[20] = {0x01, 0x7c, 0x2e, 0x91, 0x44, 0x08, 0xd3, 0x5a, 0x6b, 0xf0,
                                 0x13, 0x27, 0x9e, 0x80, 0x55, 0xc1, 0x3d, 0x02, 0xa4, 0x6f};
static const char UTM[20] = {0x8a, 0x3e, 0x51, 0x0c, 0x74, 0x2b, 0x4d, 0x19, 0xb6, 0x02,
                             0xe5, 0x9f, 0x31, 0x6d, 0x88, 0xa7, 0x00, 0x00, 0x00, 0x00};

int main(int argc, char **argv) {
    if (argc != 2)
        fail("usage: fixtures <out dir>");
    dir = argv[1];
    Pack p;
    uint8_t buf[sizeof(ODID_MessagePack_encoded)];
    ODID_Location_data loc;

    /* A serial-numbered multirotor in flight: the common case. */
    start(&p);
    basic_id(&p, ODID_IDTYPE_SERIAL_NUMBER, ODID_UATYPE_HELICOPTER_OR_MULTIROTOR, SERIAL, sizeof SERIAL - 1);
    loc = location();
    add_location(&p, &loc);
    finish(&p, buf, "serial-in-flight.bin");

    /* Every message a pack may carry, the location measured 2.5 s before it arrived, in the hour
       before, at 80 m/s (the 0.75 m/s steps) due north. */
    start(&p);
    basic_id(&p, ODID_IDTYPE_SERIAL_NUMBER, ODID_UATYPE_AEROPLANE, SERIAL, sizeof SERIAL - 1);
    basic_id(&p, ODID_IDTYPE_CAA_REGISTRATION_ID, ODID_UATYPE_AEROPLANE, CAA, sizeof CAA - 1);
    loc = location();
    loc.Direction = 0;
    loc.SpeedHorizontal = 80.25f;
    loc.TimeStamp = 3599.0f;
    add_location(&p, &loc);
    auth_page0(&p);
    self_id(&p, "Survey flight, fictional");
    system_msg(&p);
    operator_id(&p, "RUROP0000000042");
    finish(&p, buf, "full-pack-hour-before.bin");

    /* A session ID (binary) and a drone that knows nothing of its state: no position, course,
       speed, altitude or time. */
    start(&p);
    basic_id(&p, ODID_IDTYPE_SPECIFIC_SESSION_ID, ODID_UATYPE_HELICOPTER_OR_MULTIROTOR, SESSION, sizeof SESSION);
    odid_initLocationData(&loc); /* every field invalid, but the timestamp, which it leaves at 0 */
    loc.TimeStamp = INV_TIMESTAMP;
    add_location(&p, &loc);
    finish(&p, buf, "session-id-all-unknown.bin");

    /* A UTM-assigned UUID after an ID-less Basic ID, which is carried but never the identity;
       speed exactly 63.75 m/s, where the two step sizes meet, heading 359 degrees. */
    start(&p);
    basic_id(&p, ODID_IDTYPE_NONE, ODID_UATYPE_NONE, "", 0);
    basic_id(&p, ODID_IDTYPE_UTM_ASSIGNED_UUID, ODID_UATYPE_HYBRID_LIFT, UTM, sizeof UTM);
    loc = location();
    loc.Direction = 359;
    loc.SpeedHorizontal = 63.75f;
    loc.AltitudeGeo = -999.5f;
    loc.TimeStamp = 0;
    add_location(&p, &loc);
    finish(&p, buf, "utm-uuid-speed-knee.bin");

    /* A Location sent on its own, as Bluetooth 4 sends them: no ID travels with it. */
    loc = location();
    ODID_Location_encoded single;
    if (encodeLocationMessage(&single, &loc) != ODID_SUCCESS)
        fail("single");
    write_file("single-location-message.bin", (uint8_t *) &single, ODID_MESSAGE_SIZE);

    /* A pack with a Location and a Self ID, but no Basic ID. */
    start(&p);
    loc = location();
    add_location(&p, &loc);
    self_id(&p, "No ID here");
    finish(&p, buf, "no-basic-id.bin");

    /* A pack whose only Basic ID has ID type none. */
    start(&p);
    basic_id(&p, ODID_IDTYPE_NONE, ODID_UATYPE_HELICOPTER_OR_MULTIROTOR, "", 0);
    loc = location();
    add_location(&p, &loc);
    finish(&p, buf, "id-type-none.bin");

    /* A pack with two Location messages: OpenDroneID's checkPackContent refuses it. Encoded as
       one Location and a Self ID, then the Self ID's bytes replaced with the Location's. */
    start(&p);
    basic_id(&p, ODID_IDTYPE_SERIAL_NUMBER, ODID_UATYPE_HELICOPTER_OR_MULTIROTOR, SERIAL, sizeof SERIAL - 1);
    loc = location();
    add_location(&p, &loc);
    self_id(&p, "replaced");
    size_t len = finish(&p, buf, NULL);
    memcpy(buf + 3 + 2 * ODID_MESSAGE_SIZE, buf + 3 + ODID_MESSAGE_SIZE, ODID_MESSAGE_SIZE);
    write_file("two-locations.bin", buf, len);

    /* The common pack with its count raised to 3: one message short. */
    start(&p);
    basic_id(&p, ODID_IDTYPE_SERIAL_NUMBER, ODID_UATYPE_HELICOPTER_OR_MULTIROTOR, SERIAL, sizeof SERIAL - 1);
    loc = location();
    add_location(&p, &loc);
    len = finish(&p, buf, NULL);
    buf[2] = 3;
    write_file("count-past-the-end.bin", buf, len);

    /* The common pack with its latitude bytes set to 95 degrees (950000000, little-endian),
       which OpenDroneID's encoder will not write. */
    buf[2] = 2;
    const int32_t lat = 950000000;
    memcpy(buf + 3 + ODID_MESSAGE_SIZE + 5, &lat, sizeof lat);
    write_file("latitude-out-of-range.bin", buf, len);
    return 0;
}
