//! Pure-Rust FIPS 180-4 SHA-256 digest computation for content-addressed TSP blobs.

const INITIAL_HASH: [u32; 8] = [
    0x6a09_e667,
    0xbb67_ae85,
    0x3c6e_f372,
    0xa54f_f53a,
    0x510e_527f,
    0x9b05_688c,
    0x1f83_d9ab,
    0x5be0_cd19,
];

const ROUND_CONSTANTS: [u32; 64] = [
    0x428a_2f98,
    0x7137_4491,
    0xb5c0_fbcf,
    0xe9b5_dba5,
    0x3956_c25b,
    0x59f1_11f1,
    0x923f_82a4,
    0xab1c_5ed5,
    0xd807_aa98,
    0x1283_5b01,
    0x2431_85be,
    0x550c_7dc3,
    0x72be_5d74,
    0x80de_b1fe,
    0x9bdc_06a7,
    0xc19b_f174,
    0xe49b_69c1,
    0xefbe_4786,
    0x0fc1_9dc6,
    0x240c_a1cc,
    0x2de9_2c6f,
    0x4a74_84aa,
    0x5cb0_a9dc,
    0x76f9_88da,
    0x983e_5152,
    0xa831_c66d,
    0xb003_27c8,
    0xbf59_7fc7,
    0xc6e0_0bf3,
    0xd5a7_9147,
    0x06ca_6351,
    0x1429_2967,
    0x27b7_0a85,
    0x2e1b_2138,
    0x4d2c_6dfc,
    0x5338_0d13,
    0x650a_7354,
    0x766a_0abb,
    0x81c2_c92e,
    0x9272_2c85,
    0xa2bf_e8a1,
    0xa81a_664b,
    0xc24b_8b70,
    0xc76c_51a3,
    0xd192_e819,
    0xd699_0624,
    0xf40e_3585,
    0x106a_a070,
    0x19a4_c116,
    0x1e37_6c08,
    0x2748_774c,
    0x34b0_bcb5,
    0x391c_0cb3,
    0x4ed8_aa4a,
    0x5b9c_ca4f,
    0x682e_6ff3,
    0x748f_82ee,
    0x78a5_636f,
    0x84c8_7814,
    0x8cc7_0208,
    0x90be_fffa,
    0xa450_6ceb,
    0xbef9_a3f7,
    0xc671_78f2,
];

const HEX_LOWER: [u8; 16] = *b"0123456789abcdef";

/// Compute the 32-byte SHA-256 digest of `data`.
pub(crate) fn sha256_bytes(data: &[u8]) -> [u8; 32] {
    let mut state = INITIAL_HASH;
    let (blocks, rem) = data.as_chunks::<64>();
    for block in blocks {
        compress(&mut state, block);
    }

    let mut tail = [0_u8; 128];
    let tail_prefix = tail.get_mut(..rem.len());
    if let Some(slot) = tail_prefix {
        slot.copy_from_slice(rem);
    }
    if let Some(marker) = tail.get_mut(rem.len()) {
        *marker = 0x80;
    }

    let bit_len = u64::try_from(data.len())
        .unwrap_or(u64::MAX)
        .wrapping_mul(8);
    let padded_len: usize = if rem.len() < 56 { 64 } else { 128 };
    let len_start = padded_len.saturating_sub(8);
    if let Some(len_slot) = tail.get_mut(len_start..padded_len) {
        len_slot.copy_from_slice(&bit_len.to_be_bytes());
    }

    if let Some(first_block) = tail.get(..64) {
        compress(&mut state, first_block);
    }
    if padded_len == 128 {
        if let Some(second_block) = tail.get(64..128) {
            compress(&mut state, second_block);
        }
    }

    let mut digest = [0_u8; 32];
    for (word, out_chunk) in state.iter().zip(digest.as_chunks_mut::<4>().0) {
        *out_chunk = word.to_be_bytes();
    }
    digest
}

/// Compute the lowercase 64-character hexadecimal SHA-256 digest of `data`.
pub(crate) fn sha256_hex(data: &[u8]) -> String {
    let digest = sha256_bytes(data);
    let mut hex = String::with_capacity(64);
    for byte in digest {
        if let Some(&high) = HEX_LOWER.get(usize::from(byte >> 4)) {
            hex.push(char::from(high));
        }
        if let Some(&low) = HEX_LOWER.get(usize::from(byte & 0x0f)) {
            hex.push(char::from(low));
        }
    }
    hex
}

/// Whether `candidate` is a valid 64-character lowercase hexadecimal SHA-256 digest.
pub(crate) fn is_valid_sha256_hex(candidate: &str) -> bool {
    candidate.len() == 64
        && candidate
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

fn load_word(schedule: &[u32; 64], idx: usize) -> u32 {
    schedule.get(idx).copied().unwrap_or(0)
}

fn store_word(schedule: &mut [u32; 64], idx: usize, val: u32) {
    if let Some(slot) = schedule.get_mut(idx) {
        *slot = val;
    }
}

fn compress(state: &mut [u32; 8], block: &[u8]) {
    let mut schedule = [0_u32; 64];
    for (idx, &arr) in block.as_chunks::<4>().0.iter().take(16).enumerate() {
        store_word(&mut schedule, idx, u32::from_be_bytes(arr));
    }

    for idx in 16..64 {
        let w15 = load_word(&schedule, idx - 15);
        let w2 = load_word(&schedule, idx - 2);
        let s0 = w15.rotate_right(7) ^ w15.rotate_right(18) ^ (w15 >> 3);
        let s1 = w2.rotate_right(17) ^ w2.rotate_right(19) ^ (w2 >> 10);
        let next = load_word(&schedule, idx - 16)
            .wrapping_add(s0)
            .wrapping_add(load_word(&schedule, idx - 7))
            .wrapping_add(s1);
        store_word(&mut schedule, idx, next);
    }

    let [
        mut reg_a,
        mut reg_b,
        mut reg_c,
        mut reg_d,
        mut reg_e,
        mut reg_f,
        mut reg_g,
        mut reg_h,
    ] = *state;

    for idx in 0..64 {
        let big_s1 = reg_e.rotate_right(6) ^ reg_e.rotate_right(11) ^ reg_e.rotate_right(25);
        let choice = (reg_e & reg_f) ^ ((!reg_e) & reg_g);
        let k_round = ROUND_CONSTANTS.get(idx).copied().unwrap_or(0);
        let w_round = load_word(&schedule, idx);
        let temp1 = reg_h
            .wrapping_add(big_s1)
            .wrapping_add(choice)
            .wrapping_add(k_round)
            .wrapping_add(w_round);
        let big_s0 = reg_a.rotate_right(2) ^ reg_a.rotate_right(13) ^ reg_a.rotate_right(22);
        let majority = (reg_a & reg_b) ^ (reg_a & reg_c) ^ (reg_b & reg_c);
        let temp2 = big_s0.wrapping_add(majority);

        reg_h = reg_g;
        reg_g = reg_f;
        reg_f = reg_e;
        reg_e = reg_d.wrapping_add(temp1);
        reg_d = reg_c;
        reg_c = reg_b;
        reg_b = reg_a;
        reg_a = temp1.wrapping_add(temp2);
    }

    state[0] = state[0].wrapping_add(reg_a);
    state[1] = state[1].wrapping_add(reg_b);
    state[2] = state[2].wrapping_add(reg_c);
    state[3] = state[3].wrapping_add(reg_d);
    state[4] = state[4].wrapping_add(reg_e);
    state[5] = state[5].wrapping_add(reg_f);
    state[6] = state[6].wrapping_add(reg_g);
    state[7] = state[7].wrapping_add(reg_h);
}
