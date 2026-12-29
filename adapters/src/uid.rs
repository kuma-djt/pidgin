//! The CoT `uid` of a track: a UUID made from the ID its source broadcasts.
//!
//! Name-based (RFC 9562 version 5), so the same ship, aircraft or drone has the same UUID in every
//! message, after a restart and on every node, with nothing remembered. Any tool can work it out:
//! `uuid5(NAMESPACE, entity_id)`, as Python's `uuid.uuid5` does.

/// Pidgin's namespace: `uuid5(NAMESPACE_URL, "https://github.com/kuma-djt/pidgin")`. Never
/// changes: a new one would rename every track.
pub const NAMESPACE: u128 = 0xfa27_cf83_77bc_5aac_b7ce_0efd_f4e0_06b2;

/// The version 5 UUID of `entity_id` (`ais:<mmsi>`, `adsb:<hex>`) in [`NAMESPACE`].
pub fn uuid(entity_id: &str) -> String {
    let hash = sha1(&[&NAMESPACE.to_be_bytes(), entity_id.as_bytes()].concat());
    let h: String = hash.iter().map(|w| format!("{w:08x}")).collect();
    let variant = hash[2] >> 28 & 0x3 | 0x8;
    format!("{}-{}-5{}-{variant:x}{}-{}", &h[..8], &h[8..12], &h[13..16], &h[17..20], &h[20..32])
}

/// SHA-1 (FIPS 180-4), which version 5 UUIDs are defined on. It names tracks here and protects
/// nothing; written out because the crate for it would be a new dependency.
fn sha1(msg: &[u8]) -> [u32; 5] {
    let mut data = msg.to_vec();
    data.push(0x80);
    data.resize((data.len() + 8).next_multiple_of(64) - 8, 0);
    data.extend_from_slice(&(msg.len() as u64 * 8).to_be_bytes());
    let mut h: [u32; 5] = [0x6745_2301, 0xefcd_ab89, 0x98ba_dcfe, 0x1032_5476, 0xc3d2_e1f0];
    for block in data.chunks_exact(64) {
        let mut w = [0u32; 80];
        for (w, b) in w.iter_mut().zip(block.chunks_exact(4)) {
            *w = u32::from_be_bytes([b[0], b[1], b[2], b[3]]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let [mut a, mut b, mut c, mut d, mut e] = h;
        for (i, w) in w.iter().enumerate() {
            let (f, k) = match i {
                0..20 => (b & c | !b & d, 0x5a82_7999),
                20..40 => (b ^ c ^ d, 0x6ed9_eba1),
                40..60 => (b & c | b & d | c & d, 0x8f1b_bcdc),
                _ => (b ^ c ^ d, 0xca62_c1d6),
            };
            let t = a.rotate_left(5).wrapping_add(f).wrapping_add(e).wrapping_add(k).wrapping_add(*w);
            (a, b, c, d, e) = (t, a, b.rotate_left(30), c, d);
        }
        for (h, v) in h.iter_mut().zip([a, b, c, d, e]) {
            *h = h.wrapping_add(v);
        }
    }
    h
}

#[cfg(test)]
mod tests {
    use super::*;

    /// FIPS 180's own examples, one block and two.
    #[test]
    fn sha1_matches_the_fips_180_examples() {
        assert_eq!(sha1(b"abc"), [0xa999_3e36, 0x4706_816a, 0xba3e_2571, 0x7850_c26c, 0x9cd0_d89d]);
        assert_eq!(
            sha1(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            [0x8498_3e44, 0x1c3b_d26e, 0xbaae_4aa1, 0xf951_29e5, 0xe546_70f1]
        );
    }

    /// Values from Python's `uuid.uuid5`.
    #[test]
    fn a_track_uuid_is_the_one_python_makes() {
        assert_eq!(uuid("ais:999000001"), "52632077-4907-50ef-b320-42238ca86e4a");
        assert_eq!(uuid("adsb:a1b2c3"), "d2631408-a54e-583d-a24c-3bf563f36d17");
        assert_eq!(uuid(&"x".repeat(200)), "f468e30d-35e3-5e0b-b493-6236492274f9");
    }
}
