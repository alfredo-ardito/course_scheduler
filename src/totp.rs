//! Pure-Rust RFC 6238 TOTP (HMAC-SHA1), RFC 4648 Base32, one-time recovery codes,
//! and ISO/IEC 18004 QR Code SVG generator (zero extra external crates).

use argon2::password_hash::rand_core::{OsRng, RngCore};

const BASE32_ALPHABET: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
const RECOVERY_ALPHABET: &[u8; 32] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";

pub const TOTP_PERIOD_SECS: u64 = 30;
pub const TOTP_DIGITS: u32 = 6;
pub const DEFAULT_RECOVERY_CODE_COUNT: usize = 8;

// ============================================================================
// Pure-Rust SHA-1 & HMAC-SHA1 (RFC 3174 / RFC 2104)
// ============================================================================

pub fn sha1_digest(data: &[u8]) -> [u8; 20] {
    let mut h0: u32 = 0x6745_2301;
    let mut h1: u32 = 0xEFCD_AB89;
    let mut h2: u32 = 0x98BA_DCFE;
    let mut h3: u32 = 0x1032_5476;
    let mut h4: u32 = 0xC3D2_E1F0;

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut msg = Vec::with_capacity(((data.len() + 9 + 63) / 64) * 64);
    msg.extend_from_slice(data);
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0x00);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in msg.chunks_exact(64) {
        let mut w = [0u32; 80];
        for (i, word) in w.iter_mut().take(16).enumerate() {
            let off = i * 4;
            *word = u32::from_be_bytes([chunk[off], chunk[off + 1], chunk[off + 2], chunk[off + 3]]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }

        let (mut a, mut b, mut c, mut d, mut e) = (h0, h1, h2, h3, h4);
        for (i, &wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A82_7999u32),
                20..=39 => (b ^ c ^ d, 0x6ED9_EBA1u32),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1B_BCDCu32),
                _ => (b ^ c ^ d, 0xCA62_C1D6u32),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }

        h0 = h0.wrapping_add(a);
        h1 = h1.wrapping_add(b);
        h2 = h2.wrapping_add(c);
        h3 = h3.wrapping_add(d);
        h4 = h4.wrapping_add(e);
    }

    let mut out = [0u8; 20];
    out[0..4].copy_from_slice(&h0.to_be_bytes());
    out[4..8].copy_from_slice(&h1.to_be_bytes());
    out[8..12].copy_from_slice(&h2.to_be_bytes());
    out[12..16].copy_from_slice(&h3.to_be_bytes());
    out[16..20].copy_from_slice(&h4.to_be_bytes());
    out
}

pub fn hmac_sha1(key: &[u8], message: &[u8]) -> [u8; 20] {
    let mut k_block = [0u8; 64];
    if key.len() > 64 {
        let hashed = sha1_digest(key);
        k_block[..20].copy_from_slice(&hashed);
    } else {
        k_block[..key.len()].copy_from_slice(key);
    }

    let mut inner = Vec::with_capacity(64 + message.len());
    for &b in &k_block {
        inner.push(b ^ 0x36);
    }
    inner.extend_from_slice(message);
    let inner_hash = sha1_digest(&inner);

    let mut outer = [0u8; 64 + 20];
    for (i, &b) in k_block.iter().enumerate() {
        outer[i] = b ^ 0x5C;
    }
    outer[64..].copy_from_slice(&inner_hash);
    sha1_digest(&outer)
}

// ============================================================================
// Base32 (RFC 4648) & Base64 helpers
// ============================================================================

pub fn base32_encode(data: &[u8]) -> String {
    let mut out = String::with_capacity((data.len() * 8 + 4) / 5);
    let mut buffer: u32 = 0;
    let mut bits_left: u32 = 0;
    for &byte in data {
        buffer = (buffer << 8) | u32::from(byte);
        bits_left += 8;
        while bits_left >= 5 {
            bits_left -= 5;
            let idx = ((buffer >> bits_left) & 0x1F) as usize;
            out.push(BASE32_ALPHABET[idx] as char);
        }
    }
    if bits_left > 0 {
        let idx = ((buffer << (5 - bits_left)) & 0x1F) as usize;
        out.push(BASE32_ALPHABET[idx] as char);
    }
    out
}

pub fn base32_decode(input: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(input.len() * 5 / 8);
    let mut buffer: u32 = 0;
    let mut bits_left: u32 = 0;
    for ch in input.bytes() {
        if ch == b' ' || ch == b'-' || ch == b'=' || ch == b'\r' || ch == b'\n' || ch == b'\t' {
            continue;
        }
        let val = match ch {
            b'A'..=b'Z' => ch - b'A',
            b'a'..=b'z' => ch - b'a',
            b'2'..=b'7' => ch - b'2' + 26,
            _ => return None,
        };
        buffer = (buffer << 5) | u32::from(val);
        bits_left += 5;
        if bits_left >= 8 {
            bits_left -= 8;
            out.push(((buffer >> bits_left) & 0xFF) as u8);
        }
    }
    if out.is_empty() {
        None
    } else {
        Some(out)
    }
}

fn base64_encode(data: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(((data.len() + 2) / 3) * 4);
    for chunk in data.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = if chunk.len() > 1 { u32::from(chunk[1]) } else { 0 };
        let b2 = if chunk.len() > 2 { u32::from(chunk[2]) } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((n >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(n & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

// ============================================================================
// TOTP (RFC 6238 / RFC 4226) & Recovery Codes
// ============================================================================

/// Generates a fresh 160-bit Base32 TOTP secret (32 uppercase chars).
pub fn generate_secret() -> String {
    let mut bytes = [0u8; 20];
    OsRng.fill_bytes(&mut bytes);
    base32_encode(&bytes)
}

/// Formats a Base32 secret in readable 4-character groups for manual entry.
pub fn format_secret_grouped(secret: &str) -> String {
    let clean: String = secret
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .collect();
    let mut out = String::with_capacity(clean.len() + clean.len() / 4);
    for (i, ch) in clean.chars().enumerate() {
        if i > 0 && i % 4 == 0 {
            out.push(' ');
        }
        out.push(ch);
    }
    out
}

pub fn hotp_code(secret_bytes: &[u8], counter: u64) -> String {
    let mac = hmac_sha1(secret_bytes, &counter.to_be_bytes());
    let offset = (mac[19] & 0x0F) as usize;
    let bin_code = (u32::from(mac[offset] & 0x7F) << 24)
        | (u32::from(mac[offset + 1]) << 16)
        | (u32::from(mac[offset + 2]) << 8)
        | u32::from(mac[offset + 3]);
    let modulo = 10u32.pow(TOTP_DIGITS);
    format!("{:0width$}", bin_code % modulo, width = TOTP_DIGITS as usize)
}

#[cfg(test)]
pub fn totp_code(secret_bytes: &[u8], unix_secs: u64) -> String {
    hotp_code(secret_bytes, unix_secs / TOTP_PERIOD_SECS)
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// Verifies a 6-digit TOTP code allowing ±1 time step (±30 seconds) clock skew.
pub fn verify_totp(secret_base32: &str, code: &str, unix_secs: u64) -> bool {
    let cleaned: String = code
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .collect();
    if cleaned.len() != TOTP_DIGITS as usize || !cleaned.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    let Some(secret_bytes) = base32_decode(secret_base32) else {
        return false;
    };
    let current_step = unix_secs / TOTP_PERIOD_SECS;
    let candidate_bytes = cleaned.as_bytes();
    let mut matched = false;
    for delta in [-1i64, 0, 1] {
        if let Some(step) = current_step.checked_add_signed(delta) {
            let expected = hotp_code(&secret_bytes, step);
            if constant_time_eq(candidate_bytes, expected.as_bytes()) {
                matched = true;
            }
        }
    }
    matched
}

fn percent_encode_uri_component(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        let unreserved =
            b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~');
        if unreserved {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{:02X}", b));
        }
    }
    out
}

pub fn build_otpauth_uri(issuer: &str, account: &str, secret: &str) -> String {
    let enc_issuer = percent_encode_uri_component(issuer);
    let enc_account = percent_encode_uri_component(account);
    format!(
        "otpauth://totp/{enc_issuer}:{enc_account}?secret={secret}&issuer={enc_issuer}&algorithm=SHA1&digits={TOTP_DIGITS}&period={TOTP_PERIOD_SECS}"
    )
}

/// Generates `count` one-time recovery codes formatted as `XXXX-XXXX`.
pub fn generate_recovery_codes(count: usize) -> Vec<String> {
    let mut codes = Vec::with_capacity(count);
    let mut raw = [0u8; 8];
    for _ in 0..count {
        OsRng.fill_bytes(&mut raw);
        let mut s = String::with_capacity(9);
        for (i, &b) in raw.iter().enumerate() {
            if i == 4 {
                s.push('-');
            }
            s.push(RECOVERY_ALPHABET[(b & 0x1F) as usize] as char);
        }
        codes.push(s);
    }
    codes
}

/// Normalizes a user-submitted recovery code (strips spaces/hyphens, uppercases).
pub fn normalize_recovery_code(input: &str) -> String {
    input
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .map(|c| c.to_ascii_uppercase())
        .collect()
}

// ============================================================================
// Pure-Rust ISO/IEC 18004 QR Code Generator (Byte mode, EC Level M, V1..V10)
// ============================================================================

struct VersionSpec {
    version: usize,
    total_data_codewords: usize,
    ec_per_block: usize,
    group1_blocks: usize,
    group1_data_cw: usize,
    group2_blocks: usize,
    group2_data_cw: usize,
    alignment: &'static [usize],
}

// ISO/IEC 18004 Table 9 (Error Correction Level M) & Annex E alignment coordinates.
const VERSION_SPECS_M: [VersionSpec; 10] = [
    VersionSpec {
        version: 1,
        total_data_codewords: 16,
        ec_per_block: 10,
        group1_blocks: 1,
        group1_data_cw: 16,
        group2_blocks: 0,
        group2_data_cw: 0,
        alignment: &[],
    },
    VersionSpec {
        version: 2,
        total_data_codewords: 28,
        ec_per_block: 16,
        group1_blocks: 1,
        group1_data_cw: 28,
        group2_blocks: 0,
        group2_data_cw: 0,
        alignment: &[6, 18],
    },
    VersionSpec {
        version: 3,
        total_data_codewords: 44,
        ec_per_block: 26,
        group1_blocks: 1,
        group1_data_cw: 44,
        group2_blocks: 0,
        group2_data_cw: 0,
        alignment: &[6, 22],
    },
    VersionSpec {
        version: 4,
        total_data_codewords: 64,
        ec_per_block: 18,
        group1_blocks: 2,
        group1_data_cw: 32,
        group2_blocks: 0,
        group2_data_cw: 0,
        alignment: &[6, 26],
    },
    VersionSpec {
        version: 5,
        total_data_codewords: 86,
        ec_per_block: 24,
        group1_blocks: 2,
        group1_data_cw: 43,
        group2_blocks: 0,
        group2_data_cw: 0,
        alignment: &[6, 30],
    },
    VersionSpec {
        version: 6,
        total_data_codewords: 108,
        ec_per_block: 16,
        group1_blocks: 4,
        group1_data_cw: 27,
        group2_blocks: 0,
        group2_data_cw: 0,
        alignment: &[6, 34],
    },
    VersionSpec {
        version: 7,
        total_data_codewords: 124,
        ec_per_block: 18,
        group1_blocks: 4,
        group1_data_cw: 31,
        group2_blocks: 0,
        group2_data_cw: 0,
        alignment: &[6, 22, 38],
    },
    VersionSpec {
        version: 8,
        total_data_codewords: 154,
        ec_per_block: 22,
        group1_blocks: 2,
        group1_data_cw: 38,
        group2_blocks: 2,
        group2_data_cw: 39,
        alignment: &[6, 24, 42],
    },
    VersionSpec {
        version: 9,
        total_data_codewords: 182,
        ec_per_block: 22,
        group1_blocks: 3,
        group1_data_cw: 36,
        group2_blocks: 2,
        group2_data_cw: 37,
        alignment: &[6, 26, 46],
    },
    VersionSpec {
        version: 10,
        total_data_codewords: 216,
        ec_per_block: 26,
        group1_blocks: 4,
        group1_data_cw: 43,
        group2_blocks: 1,
        group2_data_cw: 44,
        alignment: &[6, 28, 50],
    },
];

fn gf_mul(mut a: u8, mut b: u8) -> u8 {
    let mut res = 0u8;
    for _ in 0..8 {
        if (b & 1) != 0 {
            res ^= a;
        }
        let hi = (a & 0x80) != 0;
        a <<= 1;
        if hi {
            a ^= 0x1D; // primitive poly x^8 + x^4 + x^3 + x^2 + 1 (0x11D)
        }
        b >>= 1;
    }
    res
}

fn rs_generator_poly(degree: usize) -> Vec<u8> {
    let mut poly = vec![1u8];
    let mut root = 1u8;
    for _ in 0..degree {
        let mut next = vec![0u8; poly.len() + 1];
        for (i, &c) in poly.iter().enumerate() {
            next[i] ^= c;
            next[i + 1] ^= gf_mul(c, root);
        }
        poly = next;
        root = gf_mul(root, 2);
    }
    poly
}

fn rs_compute_remainder(data: &[u8], ec_len: usize) -> Vec<u8> {
    let gen = rs_generator_poly(ec_len);
    let mut rem = vec![0u8; ec_len];
    for &byte in data {
        let factor = byte ^ rem[0];
        rem.rotate_left(1);
        rem[ec_len - 1] = 0;
        for i in 0..ec_len {
            rem[i] ^= gf_mul(gen[i + 1], factor);
        }
    }
    rem
}

fn push_bits(bits: &mut Vec<bool>, val: u32, len: usize) {
    for i in (0..len).rev() {
        bits.push(((val >> i) & 1) != 0);
    }
}

fn select_version_m(byte_len: usize) -> Option<&'static VersionSpec> {
    for spec in &VERSION_SPECS_M {
        let count_bits = if spec.version <= 9 { 8 } else { 16 };
        let needed_bits = 4 + count_bits + byte_len * 8;
        if needed_bits <= spec.total_data_codewords * 8 {
            return Some(spec);
        }
    }
    None
}

fn encode_qr_codewords(payload: &[u8], spec: &VersionSpec) -> Vec<u8> {
    let mut bits = Vec::with_capacity(spec.total_data_codewords * 8);
    // Byte mode indicator = 0100
    push_bits(&mut bits, 0b0100, 4);
    let count_bits = if spec.version <= 9 { 8 } else { 16 };
    push_bits(&mut bits, payload.len() as u32, count_bits);
    for &b in payload {
        push_bits(&mut bits, u32::from(b), 8);
    }

    let capacity_bits = spec.total_data_codewords * 8;
    let term_len = (capacity_bits - bits.len()).min(4);
    push_bits(&mut bits, 0, term_len);
    while bits.len() % 8 != 0 {
        bits.push(false);
    }

    let mut data_cw = Vec::with_capacity(spec.total_data_codewords);
    for chunk in bits.chunks_exact(8) {
        let mut byte = 0u8;
        for &bit in chunk {
            byte = (byte << 1) | u8::from(bit);
        }
        data_cw.push(byte);
    }
    let pad_bytes = [0xECu8, 0x11u8];
    let mut pad_idx = 0;
    while data_cw.len() < spec.total_data_codewords {
        data_cw.push(pad_bytes[pad_idx % 2]);
        pad_idx += 1;
    }

    // Split into Group 1 & Group 2 blocks and compute RS error correction codewords
    let total_blocks = spec.group1_blocks + spec.group2_blocks;
    let mut data_blocks: Vec<&[u8]> = Vec::with_capacity(total_blocks);
    let mut ec_blocks: Vec<Vec<u8>> = Vec::with_capacity(total_blocks);
    let mut offset = 0;
    for _ in 0..spec.group1_blocks {
        let slice = &data_cw[offset..offset + spec.group1_data_cw];
        offset += spec.group1_data_cw;
        ec_blocks.push(rs_compute_remainder(slice, spec.ec_per_block));
        data_blocks.push(slice);
    }
    for _ in 0..spec.group2_blocks {
        let slice = &data_cw[offset..offset + spec.group2_data_cw];
        offset += spec.group2_data_cw;
        ec_blocks.push(rs_compute_remainder(slice, spec.ec_per_block));
        data_blocks.push(slice);
    }

    let max_data_len = spec.group1_data_cw.max(spec.group2_data_cw);
    let mut interleaved = Vec::with_capacity(
        spec.total_data_codewords + total_blocks * spec.ec_per_block,
    );
    for i in 0..max_data_len {
        for block in &data_blocks {
            if i < block.len() {
                interleaved.push(block[i]);
            }
        }
    }
    for i in 0..spec.ec_per_block {
        for ec in &ec_blocks {
            interleaved.push(ec[i]);
        }
    }
    interleaved
}

fn format_info_bits_m(mask: u8) -> u16 {
    // EC Level M indicator = 00 (2 bits), followed by 3-bit mask
    let data = u16::from(mask & 0x07);
    let mut rem = data << 10;
    let poly: u16 = 0b101_0011_0111; // x^10 + x^8 + x^5 + x^4 + x^2 + x + 1
    for i in (10..=14).rev() {
        if ((rem >> i) & 1) != 0 {
            rem ^= poly << (i - 10);
        }
    }
    ((data << 10) | rem) ^ 0b101_0100_0001_0010
}

fn version_info_bits(version: usize) -> u32 {
    let data = version as u32;
    let mut rem = data << 12;
    let poly: u32 = 0b1_1111_0010_0101;
    for i in (12..=17).rev() {
        if ((rem >> i) & 1) != 0 {
            rem ^= poly << (i - 12);
        }
    }
    (data << 12) | rem
}

fn apply_format_bits(modules: &mut [Vec<bool>], size: usize, mask: u8) {
    let bits = format_info_bits_m(mask);
    // Bit 0 is LSB, bit 14 is MSB.
    let bit = |idx: usize| -> bool { ((bits >> idx) & 1) != 0 };

    // Copy 1: around top-left finder
    for i in 0..6 {
        modules[8][i] = bit(14 - i);
    }
    modules[8][7] = bit(8);
    modules[8][8] = bit(7);
    modules[7][8] = bit(6);
    for i in 0..6 {
        modules[5 - i][8] = bit(5 - i);
    }

    // Copy 2: bottom-left vertical & top-right horizontal
    for i in 0..7 {
        modules[size - 1 - i][8] = bit(14 - i);
    }
    for i in 0..8 {
        modules[8][size - 8 + i] = bit(7 - i);
    }
}

fn apply_version_bits(modules: &mut [Vec<bool>], is_func: &mut [Vec<bool>], version: usize, size: usize) {
    if version < 7 {
        return;
    }
    let bits = version_info_bits(version);
    for i in 0..18 {
        let dark = ((bits >> i) & 1) != 0;
        let a = size - 11 + (i % 3);
        let b = i / 3;
        modules[b][a] = dark;
        is_func[b][a] = true;
        modules[a][b] = dark;
        is_func[a][b] = true;
    }
}

fn mask_condition(mask: u8, r: usize, c: usize) -> bool {
    match mask {
        0 => (r + c) % 2 == 0,
        1 => r % 2 == 0,
        2 => c % 3 == 0,
        3 => (r + c) % 3 == 0,
        4 => ((r / 2) + (c / 3)) % 2 == 0,
        5 => ((r * c) % 2) + ((r * c) % 3) == 0,
        6 => (((r * c) % 2) + ((r * c) % 3)) % 2 == 0,
        7 => (((r + c) % 2) + ((r * c) % 3)) % 2 == 0,
        _ => false,
    }
}

fn compute_penalty(modules: &[Vec<bool>]) -> usize {
    let size = modules.len();
    let mut penalty = 0usize;

    // Rule 1: adjacent modules in row/col with same color
    for r in 0..size {
        let mut run_color = modules[r][0];
        let mut run_len = 1usize;
        for c in 1..size {
            if modules[r][c] == run_color {
                run_len += 1;
            } else {
                if run_len >= 5 {
                    penalty += 3 + (run_len - 5);
                }
                run_color = modules[r][c];
                run_len = 1;
            }
        }
        if run_len >= 5 {
            penalty += 3 + (run_len - 5);
        }
    }
    for c in 0..size {
        let mut run_color = modules[0][c];
        let mut run_len = 1usize;
        for r in 1..size {
            if modules[r][c] == run_color {
                run_len += 1;
            } else {
                if run_len >= 5 {
                    penalty += 3 + (run_len - 5);
                }
                run_color = modules[r][c];
                run_len = 1;
            }
        }
        if run_len >= 5 {
            penalty += 3 + (run_len - 5);
        }
    }

    // Rule 2: 2x2 blocks of same color
    for r in 0..(size - 1) {
        for c in 0..(size - 1) {
            let color = modules[r][c];
            if modules[r][c + 1] == color
                && modules[r + 1][c] == color
                && modules[r + 1][c + 1] == color
            {
                penalty += 3;
            }
        }
    }

    // Rule 3: finder-like 1:1:3:1:1 patterns preceded/followed by 4 light modules
    const PAT_A: [bool; 11] = [true, false, true, true, true, false, true, false, false, false, false];
    const PAT_B: [bool; 11] = [false, false, false, false, true, false, true, true, true, false, true];
    for r in 0..size {
        for c in 0..=(size - 11) {
            let mut ma = true;
            let mut mb = true;
            for k in 0..11 {
                if modules[r][c + k] != PAT_A[k] {
                    ma = false;
                }
                if modules[r][c + k] != PAT_B[k] {
                    mb = false;
                }
            }
            if ma || mb {
                penalty += 40;
            }
        }
    }
    for c in 0..size {
        for r in 0..=(size - 11) {
            let mut ma = true;
            let mut mb = true;
            for k in 0..11 {
                if modules[r + k][c] != PAT_A[k] {
                    ma = false;
                }
                if modules[r + k][c] != PAT_B[k] {
                    mb = false;
                }
            }
            if ma || mb {
                penalty += 40;
            }
        }
    }

    // Rule 4: dark module balance
    let total = size * size;
    let dark = modules
        .iter()
        .flat_map(|row| row.iter())
        .filter(|&&m| m)
        .count();
    let pct_diff = ((dark * 200).abs_diff(total * 100)) / total;
    penalty += (pct_diff / 5) * 10;

    penalty
}

/// Generates a QR code boolean matrix (`true` = dark module) for `text`.
pub fn generate_qr_matrix(text: &str) -> Result<Vec<Vec<bool>>, String> {
    let payload = text.as_bytes();
    let spec = select_version_m(payload.len())
        .ok_or_else(|| format!("QR payload too long ({} bytes)", payload.len()))?;
    let size = 17 + 4 * spec.version;
    let mut modules = vec![vec![false; size]; size];
    let mut is_func = vec![vec![false; size]; size];

    let set_func = |mods: &mut [Vec<bool>], func: &mut [Vec<bool>], r: usize, c: usize, dark: bool| {
        mods[r][c] = dark;
        func[r][c] = true;
    };

    // 1. Finder patterns + 1-module white separator
    let finder_origins = [(0usize, 0usize), (0, size - 7), (size - 7, 0)];
    for &(or, oc) in &finder_origins {
        for dr in -1isize..=7 {
            for dc in -1isize..=7 {
                let r = or as isize + dr;
                let c = oc as isize + dc;
                if r < 0 || c < 0 || r >= size as isize || c >= size as isize {
                    continue;
                }
                let dist = (dr - 3).abs().max((dc - 3).abs());
                let dark = dist != 2 && dist != 4;
                set_func(&mut modules, &mut is_func, r as usize, c as usize, dark);
            }
        }
    }

    // 2. Timing patterns
    for i in 8..(size - 8) {
        let dark = i % 2 == 0;
        if !is_func[6][i] {
            set_func(&mut modules, &mut is_func, 6, i, dark);
        }
        if !is_func[i][6] {
            set_func(&mut modules, &mut is_func, i, 6, dark);
        }
    }

    // 3. Alignment patterns (skipping only the 3 corners occupied by finder patterns)
    let align_len = spec.alignment.len();
    for (ri, &ar) in spec.alignment.iter().enumerate() {
        for (ci, &ac) in spec.alignment.iter().enumerate() {
            let overlaps_finder = (ri == 0 && ci == 0)
                || (ri == 0 && ci + 1 == align_len)
                || (ri + 1 == align_len && ci == 0);
            if overlaps_finder {
                continue;
            }
            for dr in -2isize..=2 {
                for dc in -2isize..=2 {
                    let dist = dr.abs().max(dc.abs());
                    let dark = dist != 1;
                    set_func(
                        &mut modules,
                        &mut is_func,
                        (ar as isize + dr) as usize,
                        (ac as isize + dc) as usize,
                        dark,
                    );
                }
            }
        }
    }

    // 4. Dark module & reserve format info areas
    set_func(&mut modules, &mut is_func, 4 * spec.version + 9, 8, true);
    for i in 0..9 {
        if i != 6 {
            is_func[8][i] = true;
            is_func[i][8] = true;
        }
    }
    for i in 0..8 {
        is_func[8][size - 8 + i] = true;
        is_func[size - 1 - i][8] = true;
    }

    // 5. Version info bits (V7..V10)
    apply_version_bits(&mut modules, &mut is_func, spec.version, size);

    // 6. Place data + EC bits in zigzag column pairs (right to left, skipping col 6)
    let codewords = encode_qr_codewords(payload, spec);
    let mut bit_idx = 0usize;
    let total_bits = codewords.len() * 8;
    let mut right = size as isize - 1;
    let mut upward = true;
    while right >= 1 {
        if right == 6 {
            right -= 1;
        }
        for step in 0..size {
            let r = if upward { size - 1 - step } else { step };
            for j in 0..2 {
                let c = (right - j as isize) as usize;
                if !is_func[r][c] {
                    let dark = if bit_idx < total_bits {
                        let byte = codewords[bit_idx / 8];
                        let shift = 7 - (bit_idx % 8);
                        bit_idx += 1;
                        ((byte >> shift) & 1) != 0
                    } else {
                        false
                    };
                    modules[r][c] = dark;
                }
            }
        }
        upward = !upward;
        right -= 2;
    }

    // 7. Pick optimal mask (0..8) minimizing ISO/IEC 18004 penalty
    let mut best_mask = 0u8;
    let mut best_penalty = usize::MAX;
    let mut best_matrix = modules.clone();
    for mask in 0..8u8 {
        let mut candidate = modules.clone();
        for r in 0..size {
            for c in 0..size {
                if !is_func[r][c] && mask_condition(mask, r, c) {
                    candidate[r][c] = !candidate[r][c];
                }
            }
        }
        apply_format_bits(&mut candidate, size, mask);
        let penalty = compute_penalty(&candidate);
        if penalty < best_penalty {
            best_penalty = penalty;
            best_mask = mask;
            best_matrix = candidate;
        }
    }
    let _ = best_mask;

    Ok(best_matrix)
}

/// Renders a crisp, scannable QR code SVG with a 4-module white quiet zone.
pub fn qr_to_svg(text: &str) -> Result<String, String> {
    let matrix = generate_qr_matrix(text)?;
    let size = matrix.len();
    let quiet = 4usize;
    let total = size + quiet * 2;
    let mut path = String::with_capacity(size * size * 4);
    for (r, row) in matrix.iter().enumerate() {
        let mut c = 0;
        while c < size {
            if row[c] {
                let start = c;
                while c < size && row[c] {
                    c += 1;
                }
                let run = c - start;
                path.push_str(&format!("M{},{}h{}v1h-{}z", start + quiet, r + quiet, run, run));
            } else {
                c += 1;
            }
        }
    }
    Ok(format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {total} {total}\" width=\"220\" height=\"220\" shape-rendering=\"crispEdges\" role=\"img\" aria-label=\"QR Code\"><rect width=\"100%\" height=\"100%\" fill=\"#ffffff\"/><path d=\"{path}\" fill=\"#0f172a\"/></svg>"
    ))
}

/// Renders a QR code as an inline `data:image/svg+xml;base64,...` URI for `<img src="...">`.
pub fn qr_to_data_uri(text: &str) -> Result<String, String> {
    let svg = qr_to_svg(text)?;
    Ok(format!(
        "data:image/svg+xml;base64,{}",
        base64_encode(svg.as_bytes())
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hmac_sha1_matches_rfc2202_vectors() {
        // RFC 2202 Test Case 1
        let key1 = [0x0bu8; 20];
        let mac1 = hmac_sha1(&key1, b"Hi There");
        let hex1: String = mac1.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(hex1, "b617318655057264e28bc0b6fb378c8ef146be00");

        // RFC 2202 Test Case 2
        let mac2 = hmac_sha1(b"Jefe", b"what do ya want for nothing?");
        let hex2: String = mac2.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(hex2, "effcdf6ae5eb2fa2d27416d5f184df9c259a7c79");
    }

    #[test]
    fn totp_matches_rfc6238_sha1_vectors() {
        // RFC 6238 Appendix B test secret = "12345678901234567890" (20 bytes)
        let secret_bytes = b"12345678901234567890";
        let secret_b32 = base32_encode(secret_bytes);
        assert_eq!(base32_decode(&secret_b32).unwrap(), secret_bytes);

        // RFC 6238 Table 1 (8-digit values truncated to last 6 digits):
        // T=59 -> 94287082 -> 287082
        // T=1111111109 -> 07081804 -> 081804
        // T=1111111111 -> 14050471 -> 050471
        // T=1234567890 -> 89005924 -> 005924
        // T=2000000000 -> 69279037 -> 279037
        assert_eq!(totp_code(secret_bytes, 59), "287082");
        assert_eq!(totp_code(secret_bytes, 1_111_111_109), "081804");
        assert_eq!(totp_code(secret_bytes, 1_111_111_111), "050471");
        assert_eq!(totp_code(secret_bytes, 1_234_567_890), "005924");
        assert_eq!(totp_code(secret_bytes, 2_000_000_000), "279037");

        // Clock skew ±1 step acceptance & rejection outside skew
        assert!(verify_totp(&secret_b32, "005924", 1_234_567_890));
        assert!(verify_totp(&secret_b32, "005924", 1_234_567_890 + 30));
        assert!(verify_totp(&secret_b32, "005924", 1_234_567_890 - 30));
        assert!(!verify_totp(&secret_b32, "005924", 1_234_567_890 + 90));
        assert!(!verify_totp(&secret_b32, "999999", 1_234_567_890));
    }

    #[test]
    fn recovery_codes_and_qr_svg_generate_cleanly() {
        let codes = generate_recovery_codes(DEFAULT_RECOVERY_CODE_COUNT);
        assert_eq!(codes.len(), 8);
        for c in &codes {
            assert_eq!(c.len(), 9);
            assert_eq!(c.as_bytes()[4], b'-');
            assert_eq!(normalize_recovery_code(c).len(), 8);
        }

        let secret = generate_secret();
        assert_eq!(secret.len(), 32);
        let uri = build_otpauth_uri("Course Scheduler", "mario.rossi", &secret);
        assert!(uri.starts_with("otpauth://totp/Course%20Scheduler:mario.rossi?secret="));

        let data_uri = qr_to_data_uri(&uri).unwrap();
        assert!(data_uri.starts_with("data:image/svg+xml;base64,"));

        let matrix = generate_qr_matrix(&uri).unwrap();
        let n = matrix.len();
        assert!(n >= 41 && n <= 57); // Version 6..10
        // Verify top-left finder pattern center (3,3) is dark and ring (1,1) is light
        assert!(matrix[3][3]);
        assert!(!matrix[1][1]);
        assert!(matrix[0][0]);
    }
}
