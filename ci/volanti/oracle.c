/* VolAnti's own packet code, for the CI checks: built by ci/volanti/fetch.sh against the
 * firmware's lora_proto.c at the pinned commit. Never a dependency of any crate.
 *
 *   oracle fixtures <dir>   write the adapter fixtures, each built by lora_pkt_build (a packet
 *                           no unit builds is that build with bytes changed, its CRC remade by
 *                           lora_crc16), so the committed files are what a unit sends
 *   oracle read             one packet per line on stdin, as hex; one JSON line each:
 *                           {"verdict": <LORA_RX_*>} and, when it is LORA_RX_OK, the fields
 *                           lora_pkt_parse wrote, and reserved, which it does not read
 */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "lora_proto.h"

static void write_file(const char *dir, const char *name, const uint8_t *p, int n) {
    char path[512];
    snprintf(path, sizeof path, "%s/%s", dir, name);
    FILE *f = fopen(path, "wb");
    if (!f || fwrite(p, 1, (size_t) n, f) != (size_t) n || fclose(f)) {
        perror(path);
        exit(1);
    }
}

/* Bytes `at` to `at + n` set to `v`, then the CRC remade, as a sender that wrote them would. */
static void set(uint8_t *p, int at, const uint8_t *v, int n) {
    memcpy(p + at, v, (size_t) n);
    uint16_t c = lora_crc16(p, LORA_PKT_BYTES - 2);
    p[16] = (uint8_t) (c & 0xFF);
    p[17] = (uint8_t) (c >> 8);
}

static int fixtures(const char *dir) {
    uint8_t p[LORA_PKT_BYTES];
    const lora_pkt_t t4 = {.device_id = 0x1A2B, .seq = 7, .tier = 4, .epoch = 3, .score_x100 = 1234, .thr1_milli = 2500};
    lora_pkt_build(p, &t4);
    write_file(dir, "alert-t4.bin", p, LORA_PKT_BYTES);

    /* An older unit: no boot counter, score or threshold. No site is declared for it. */
    const lora_pkt_t old = {.device_id = 0x00C5, .seq = 0, .tier = 1};
    lora_pkt_build(p, &old);
    write_file(dir, "alert-v1-older-unit.bin", p, LORA_PKT_BYTES);

    const lora_pkt_t t2 = {.device_id = 0x1A2B, .seq = 8, .tier = 2, .epoch = 3, .score_x100 = 310, .thr1_milli = 2500};
    lora_pkt_build(p, &t2);
    set(p, 14, (const uint8_t[]) {0x4E, 0x41}, 2); /* a later unit's use of the reserved bytes */
    write_file(dir, "alert-t2-reserved-set.bin", p, LORA_PKT_BYTES);

    /* What lora_link_send_test queues: tier V1, flagged TEST, score 0. */
    const lora_pkt_t drill = {.device_id = 0x1A2B, .seq = 9, .tier = 1, .flags = LORA_FLAG_TEST, .epoch = 3};
    lora_pkt_build(p, &drill);
    write_file(dir, "test-drill.bin", p, LORA_PKT_BYTES);

    const lora_pkt_t link = {.device_id = 0x1A2B, .seq = 10, .flags = LORA_FLAG_LINKREQ, .epoch = 3};
    lora_pkt_build(p, &link);
    write_file(dir, "link-request.bin", p, LORA_PKT_BYTES);

    const lora_pkt_t relayed = {.device_id = 0x1A2B, .seq = 7, .hop = 1, .tier = 4, .epoch = 3};
    lora_pkt_build(p, &relayed);
    write_file(dir, "relayed.bin", p, LORA_PKT_BYTES);

    const lora_pkt_t none = {.device_id = 0x1A2B, .seq = 11, .tier = 0, .epoch = 3};
    lora_pkt_build(p, &none);
    write_file(dir, "tier-0.bin", p, LORA_PKT_BYTES);

    lora_pkt_build(p, &t4);
    p[8] ^= 0x01; /* tier 4 becomes 5 on the air; the CRC no longer matches */
    write_file(dir, "bad-crc.bin", p, LORA_PKT_BYTES);

    lora_pkt_build(p, &t4);
    set(p, 2, (const uint8_t[]) {1}, 1);
    write_file(dir, "version-1.bin", p, LORA_PKT_BYTES);

    lora_pkt_build(p, &t4);
    write_file(dir, "truncated.bin", p, LORA_PKT_BYTES - 1);
    return 0;
}

static int read_lines(void) {
    char line[256];
    while (fgets(line, sizeof line, stdin)) {
        uint8_t raw[64];
        int n = 0;
        unsigned byte;
        for (const char *h = line; n < (int) sizeof raw && sscanf(h, "%2x", &byte) == 1; h += 2)
            raw[n++] = (uint8_t) byte;
        lora_pkt_t p;
        int v = lora_pkt_parse(raw, n, &p);
        printf("{\"verdict\": %d", v);
        if (v == LORA_RX_OK)
            printf(", \"device_id\": %u, \"seq\": %u, \"hop\": %u, \"tier\": %u, \"flags\": %u, \"epoch\": %u, "
                   "\"score_x100\": %u, \"thr1_milli\": %u, \"reserved\": %u",
                   p.device_id, p.seq, p.hop, p.tier, p.flags, p.epoch, p.score_x100, p.thr1_milli,
                   (unsigned) raw[14] | (unsigned) raw[15] << 8);
        printf("}\n");
    }
    return 0;
}

int main(int argc, char **argv) {
    if (argc == 3 && !strcmp(argv[1], "fixtures"))
        return fixtures(argv[2]);
    if (argc == 2 && !strcmp(argv[1], "read"))
        return read_lines();
    fprintf(stderr, "usage: oracle fixtures <dir> | oracle read\n");
    return 2;
}
