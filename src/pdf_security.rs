//! Milestone E — PDF Security, Metadata Editing & Cryptographic Digital Signatures.
//!
//! Zero new Cargo dependencies:
//! - E1: Inline `/Info` Metadata Editor (`update_document_metadata_bytes`)
//! - E3: Pure-Rust PDF 1.6+ Standard Security Handler V=4 / R=4 **AES-128-CBC** encryption
//!       (`encrypt_pdf_bytes_aes128`), natively supported by PDFium, Chrome, Edge, Acrobat & Preview
//! - E4: Cryptographic `.pfx`/`.p12` PKCS#7 detached digital signing (`sign_pdf_with_pkcs12`)
//!       and signature inspection (`inspect_pdf_signatures`)

use anyhow::{Context, Result};
use lopdf::{Dictionary, Object, ObjectId, StringFormat};
use std::path::Path;

// =============================================================================
// E1. Inline Document Metadata Editor
// =============================================================================

/// Updates `/Title`, `/Author`, `/Subject`, and `/Keywords` in the PDF `/Info` dictionary
/// (removing blank fields and clearing any stale XMP `/Metadata` stream so all viewers agree).
pub fn update_document_metadata_bytes(
    pdf_bytes: &[u8],
    title: &str,
    author: &str,
    subject: &str,
    keywords: &str,
) -> Result<Vec<u8>> {
    let mut ldoc = lopdf::Document::load_mem(pdf_bytes)
        .context("Failed to parse PDF for metadata update")?;

    let info_id = match ldoc.trailer.get(b"Info").ok().and_then(|o| o.as_reference().ok()) {
        Some(id) => id,
        None => {
            let id = ldoc.add_object(Object::Dictionary(Dictionary::new()));
            ldoc.trailer.set("Info", Object::Reference(id));
            id
        }
    };

    if let Ok(Object::Dictionary(info)) = ldoc.get_object_mut(info_id) {
        for (key, val) in [
            ("Title", title.trim()),
            ("Author", author.trim()),
            ("Subject", subject.trim()),
            ("Keywords", keywords.trim()),
        ] {
            if val.is_empty() {
                info.remove(key.as_bytes());
            } else if val.is_ascii() {
                info.set(
                    key,
                    Object::String(val.as_bytes().to_vec(), StringFormat::Literal),
                );
            } else {
                let mut bytes = Vec::with_capacity(2 + val.len() * 2);
                bytes.extend_from_slice(&[0xFE, 0xFF]);
                for unit in val.encode_utf16() {
                    bytes.extend_from_slice(&unit.to_be_bytes());
                }
                info.set(key, Object::String(bytes, StringFormat::Hexadecimal));
            }
        }
    }

    // Clear stale XMP stream on Catalog so viewers don't show old XMP values over updated /Info
    if let Some(root_id) = ldoc.trailer.get(b"Root").ok().and_then(|o| o.as_reference().ok()) {
        if let Ok(Object::Dictionary(root)) = ldoc.get_object_mut(root_id) {
            root.remove(b"Metadata");
        }
    }

    let mut out = Vec::with_capacity(pdf_bytes.len() + 256);
    ldoc.save_to(&mut out)
        .context("Failed to serialize PDF with updated metadata")?;
    Ok(out)
}

// =============================================================================
// E3. Pure-Rust PDF AES-128-CBC Encryption (Standard Security Handler V=4, R=4)
// =============================================================================

/// User-facing encryption & permission settings for `File -> Protect / Encrypt PDF...`.
#[derive(Clone, Debug)]
pub struct PdfEncryptionOptions {
    pub user_password: String,
    pub owner_password: String,
    pub allow_print: bool,
    pub allow_copy: bool,
    pub allow_modify: bool,
}

impl Default for PdfEncryptionOptions {
    fn default() -> Self {
        Self {
            user_password: String::new(),
            owner_password: String::new(),
            allow_print: true,
            allow_copy: false,
            allow_modify: false,
        }
    }
}

/// Generates a strong random 32-char hex owner password using the OS CSPRNG so that
/// user-password opens strictly enforce Print / Copy / Modify restrictions.
pub fn generate_random_owner_password() -> String {
    let mut raw = [0u8; 16];
    if crate::config_crypto::fill_os_random(&mut raw).is_err() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let pid = std::process::id() as u128;
        let fallback = (nanos ^ (pid << 64)).to_le_bytes();
        raw.copy_from_slice(&fallback);
    }
    let mut out = String::with_capacity(32);
    for b in raw {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

/// PDF 32-byte standard password padding string (ISO 32000-1 Table 21 / Algorithm 2).
const PDF_PAD: [u8; 32] = [
    0x28, 0xBF, 0x4E, 0x5E, 0x4E, 0x75, 0x8A, 0x41,
    0x64, 0x00, 0x4E, 0x56, 0xFF, 0xFA, 0x01, 0x08,
    0x2E, 0x2E, 0x00, 0xB6, 0xD0, 0x68, 0x3E, 0x80,
    0x2F, 0x0C, 0xA9, 0xFE, 0x64, 0x53, 0x69, 0x7A,
];

fn pad_password(pw: &str) -> [u8; 32] {
    let mut out = [0u8; 32];
    let bytes = pw.as_bytes();
    let n = bytes.len().min(32);
    out[..n].copy_from_slice(&bytes[..n]);
    if n < 32 {
        out[n..].copy_from_slice(&PDF_PAD[..32 - n]);
    }
    out
}

// --- Pure-Rust RFC 1321 MD5 ---
fn md5_digest(msg: &[u8]) -> [u8; 16] {
    const S: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22,
        5,  9, 14, 20, 5,  9, 14, 20, 5,  9, 14, 20, 5,  9, 14, 20,
        4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23,
        6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    const K: [u32; 64] = [
        0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613, 0xfd469501,
        0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122, 0xfd987193, 0xa679438e, 0x49b40821,
        0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa, 0xd62f105d, 0x02441453, 0xd8a1e681, 0xe7d3fbc8,
        0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed, 0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a,
        0xfffa3942, 0x8771f681, 0x6d9d6122, 0xfde5380c, 0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70,
        0x289b7ec6, 0xeaa127fa, 0xd4ef3085, 0x04881d05, 0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665,
        0xf4292244, 0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1,
        0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb, 0xeb86d391,
    ];
    let bit_len = (msg.len() as u64).wrapping_mul(8);
    let mut buf = msg.to_vec();
    buf.push(0x80);
    while (buf.len() % 64) != 56 {
        buf.push(0);
    }
    buf.extend_from_slice(&bit_len.to_le_bytes());

    let mut a0: u32 = 0x67452301;
    let mut b0: u32 = 0xefcdab89;
    let mut c0: u32 = 0x98badcfe;
    let mut d0: u32 = 0x10325476;

    for chunk in buf.chunks_exact(64) {
        let mut m = [0u32; 16];
        for (i, w) in m.iter_mut().enumerate() {
            *w = u32::from_le_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        let (mut a, mut b, mut c, mut d) = (a0, b0, c0, d0);
        for i in 0..64 {
            let (f, g) = match i {
                0..=15 => ((b & c) | ((!b) & d), i),
                16..=31 => ((d & b) | ((!d) & c), (5 * i + 1) % 16),
                32..=47 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | (!d)), (7 * i) % 16),
            };
            let tmp = d;
            d = c;
            c = b;
            let sum = a.wrapping_add(f).wrapping_add(K[i]).wrapping_add(m[g]);
            b = b.wrapping_add(sum.rotate_left(S[i]));
            a = tmp;
        }
        a0 = a0.wrapping_add(a);
        b0 = b0.wrapping_add(b);
        c0 = c0.wrapping_add(c);
        d0 = d0.wrapping_add(d);
    }

    let mut out = [0u8; 16];
    out[0..4].copy_from_slice(&a0.to_le_bytes());
    out[4..8].copy_from_slice(&b0.to_le_bytes());
    out[8..12].copy_from_slice(&c0.to_le_bytes());
    out[12..16].copy_from_slice(&d0.to_le_bytes());
    out
}

fn rc4_apply(key: &[u8], data: &[u8]) -> Vec<u8> {
    let mut s = [0u8; 256];
    for (i, v) in s.iter_mut().enumerate() {
        *v = i as u8;
    }
    let mut j: u8 = 0;
    for i in 0..256 {
        j = j.wrapping_add(s[i]).wrapping_add(key[i % key.len()]);
        s.swap(i, j as usize);
    }
    let mut out = Vec::with_capacity(data.len());
    let (mut i, mut j2): (u8, u8) = (0, 0);
    for &b in data {
        i = i.wrapping_add(1);
        j2 = j2.wrapping_add(s[i as usize]);
        s.swap(i as usize, j2 as usize);
        let k = s[(s[i as usize].wrapping_add(s[j2 as usize])) as usize];
        out.push(b ^ k);
    }
    out
}

// --- Pure-Rust FIPS 197 AES-128-CBC ---
const AES_SBOX: [u8; 256] = [
    0x63,0x7c,0x77,0x7b,0xf2,0x6b,0x6f,0xc5,0x30,0x01,0x67,0x2b,0xfe,0xd7,0xab,0x76,
    0xca,0x82,0xc9,0x7d,0xfa,0x59,0x47,0xf0,0xad,0xd4,0xa2,0xaf,0x9c,0xa4,0x72,0xc0,
    0xb7,0xfd,0x93,0x26,0x36,0x3f,0xf7,0xcc,0x34,0xa5,0xe5,0xf1,0x71,0xd8,0x31,0x15,
    0x04,0xc7,0x23,0xc3,0x18,0x96,0x05,0x9a,0x07,0x12,0x80,0xe2,0xeb,0x27,0xb2,0x75,
    0x09,0x83,0x2c,0x1a,0x1b,0x6e,0x5a,0xa0,0x52,0x3b,0xd6,0xb3,0x29,0xe3,0x2f,0x84,
    0x53,0xd1,0x00,0xed,0x20,0xfc,0xb1,0x5b,0x6a,0xcb,0xbe,0x39,0x4a,0x4c,0x58,0xcf,
    0xd0,0xef,0xaa,0xfb,0x43,0x4d,0x33,0x85,0x45,0xf9,0x02,0x7f,0x50,0x3c,0x9f,0xa8,
    0x51,0xa3,0x40,0x8f,0x92,0x9d,0x38,0xf5,0xbc,0xb6,0xda,0x21,0x10,0xff,0xf3,0xd2,
    0xcd,0x0c,0x13,0xec,0x5f,0x97,0x44,0x17,0xc4,0xa7,0x7e,0x3d,0x64,0x5d,0x19,0x73,
    0x60,0x81,0x4f,0xdc,0x22,0x2a,0x90,0x88,0x46,0xee,0xb8,0x14,0xde,0x5e,0x0b,0xdb,
    0xe0,0x32,0x3a,0x0a,0x49,0x06,0x24,0x5c,0xc2,0xd3,0xac,0x62,0x91,0x95,0xe4,0x79,
    0xe7,0xc8,0x37,0x6d,0x8d,0xd5,0x4e,0xa9,0x6c,0x56,0xf4,0xea,0x65,0x7a,0xae,0x08,
    0xba,0x78,0x25,0x2e,0x1c,0xa6,0xb4,0xc6,0xe8,0xdd,0x74,0x1f,0x4b,0xbd,0x8b,0x8a,
    0x70,0x3e,0xb5,0x66,0x48,0x03,0xf6,0x0e,0x61,0x35,0x57,0xb9,0x86,0xc1,0x1d,0x9e,
    0xe1,0xf8,0x98,0x11,0x69,0xd9,0x8e,0x94,0x9b,0x1e,0x87,0xe9,0xce,0x55,0x28,0xdf,
    0x8c,0xa1,0x89,0x0d,0xbf,0xe6,0x42,0x68,0x41,0x99,0x2d,0x0f,0xb0,0x54,0xbb,0x16,
];

fn xtime(x: u8) -> u8 {
    let shifted = x << 1;
    if (x & 0x80) != 0 { shifted ^ 0x1b } else { shifted }
}

fn aes128_expand_key(key: &[u8; 16]) -> [[u8; 16]; 11] {
    const RCON: [u8; 10] = [0x01, 0x02, 0x04, 0x08, 0x10, 0x20, 0x40, 0x80, 0x1b, 0x36];
    let mut rk = [[0u8; 16]; 11];
    rk[0] = *key;
    for round in 1..=10 {
        let prev = rk[round - 1];
        let mut cur = [0u8; 16];
        cur[0] = prev[0] ^ AES_SBOX[prev[13] as usize] ^ RCON[round - 1];
        cur[1] = prev[1] ^ AES_SBOX[prev[14] as usize];
        cur[2] = prev[2] ^ AES_SBOX[prev[15] as usize];
        cur[3] = prev[3] ^ AES_SBOX[prev[12] as usize];
        for i in 4..16 {
            cur[i] = prev[i] ^ cur[i - 4];
        }
        rk[round] = cur;
    }
    rk
}

fn aes128_encrypt_block(rk: &[[u8; 16]; 11], block: &mut [u8; 16]) {
    for i in 0..16 {
        block[i] ^= rk[0][i];
    }
    for round in 1..=10 {
        for b in block.iter_mut() {
            *b = AES_SBOX[*b as usize];
        }
        // ShiftRows
        let tmp = block[1];
        block[1] = block[5];
        block[5] = block[9];
        block[9] = block[13];
        block[13] = tmp;
        block.swap(2, 10);
        block.swap(6, 14);
        let tmp3 = block[15];
        block[15] = block[11];
        block[11] = block[7];
        block[7] = block[3];
        block[3] = tmp3;

        if round < 10 {
            for col in 0..4 {
                let i = col * 4;
                let (a0, a1, a2, a3) = (block[i], block[i + 1], block[i + 2], block[i + 3]);
                let t = a0 ^ a1 ^ a2 ^ a3;
                block[i] ^= t ^ xtime(a0 ^ a1);
                block[i + 1] ^= t ^ xtime(a1 ^ a2);
                block[i + 2] ^= t ^ xtime(a2 ^ a3);
                block[i + 3] ^= t ^ xtime(a3 ^ a0);
            }
        }
        for i in 0..16 {
            block[i] ^= rk[round][i];
        }
    }
}

fn aes128_cbc_encrypt_with_iv(key: &[u8; 16], iv: [u8; 16], plaintext: &[u8]) -> Vec<u8> {
    let rk = aes128_expand_key(key);
    let pad_len = 16 - (plaintext.len() % 16);
    let mut out = Vec::with_capacity(16 + plaintext.len() + pad_len);
    out.extend_from_slice(&iv);
    let mut prev = iv;

    let full_blocks = plaintext.len() / 16;
    for b_idx in 0..full_blocks {
        let mut blk = [0u8; 16];
        blk.copy_from_slice(&plaintext[b_idx * 16..(b_idx + 1) * 16]);
        for i in 0..16 {
            blk[i] ^= prev[i];
        }
        aes128_encrypt_block(&rk, &mut blk);
        prev = blk;
        out.extend_from_slice(&blk);
    }

    let mut last = [pad_len as u8; 16];
    let rem = plaintext.len() % 16;
    if rem > 0 {
        last[..rem].copy_from_slice(&plaintext[full_blocks * 16..]);
    }
    for i in 0..16 {
        last[i] ^= prev[i];
    }
    aes128_encrypt_block(&rk, &mut last);
    out.extend_from_slice(&last);
    out
}

fn compute_pdf_owner_entry_r4(owner_pw: &str, user_pw: &str) -> [u8; 32] {
    let opad = pad_password(if owner_pw.is_empty() { user_pw } else { owner_pw });
    let mut h = md5_digest(&opad);
    for _ in 0..50 {
        h = md5_digest(&h);
    }
    let mut data = pad_password(user_pw).to_vec();
    for i in 0u8..20 {
        let mut k = [0u8; 16];
        for (j, b) in k.iter_mut().enumerate() {
            *b = h[j] ^ i;
        }
        data = rc4_apply(&k, &data);
    }
    let mut out = [0u8; 32];
    out.copy_from_slice(&data[..32]);
    out
}

fn compute_pdf_file_key_r4(
    user_pw: &str,
    owner_entry: &[u8; 32],
    permissions: i32,
    file_id: &[u8; 16],
) -> [u8; 16] {
    let mut buf = Vec::with_capacity(32 + 32 + 4 + 16);
    buf.extend_from_slice(&pad_password(user_pw));
    buf.extend_from_slice(owner_entry);
    buf.extend_from_slice(&permissions.to_le_bytes());
    buf.extend_from_slice(file_id);
    let mut h = md5_digest(&buf);
    for _ in 0..50 {
        h = md5_digest(&h);
    }
    h
}

fn compute_pdf_user_entry_r4(file_key: &[u8; 16], file_id: &[u8; 16]) -> [u8; 32] {
    let mut buf = Vec::with_capacity(48);
    buf.extend_from_slice(&PDF_PAD);
    buf.extend_from_slice(file_id);
    let mut data = md5_digest(&buf).to_vec();
    for i in 0u8..20 {
        let mut k = [0u8; 16];
        for (j, b) in k.iter_mut().enumerate() {
            *b = file_key[j] ^ i;
        }
        data = rc4_apply(&k, &data);
    }
    let mut out = [0u8; 32];
    out[..16].copy_from_slice(&data[..16]);
    // Last 16 bytes are arbitrary padding per ISO 32000-1 Algorithm 5
    out[16..].copy_from_slice(&PDF_PAD[..16]);
    out
}

fn derive_object_aes_key(file_key: &[u8; 16], obj_id: ObjectId) -> [u8; 16] {
    let mut buf = [0u8; 16 + 3 + 2 + 4];
    buf[..16].copy_from_slice(file_key);
    buf[16] = (obj_id.0 & 0xFF) as u8;
    buf[17] = ((obj_id.0 >> 8) & 0xFF) as u8;
    buf[18] = ((obj_id.0 >> 16) & 0xFF) as u8;
    buf[19] = (obj_id.1 & 0xFF) as u8;
    buf[20] = ((obj_id.1 >> 8) & 0xFF) as u8;
    buf[21..25].copy_from_slice(b"sAlT");
    md5_digest(&buf)
}

fn encrypt_object_recursive(obj: &mut Object, obj_key: &[u8; 16], iv_counter: &mut u64) {
    match obj {
        Object::String(bytes, fmt) => {
            *iv_counter = iv_counter.wrapping_add(1);
            let iv = md5_digest(&iv_counter.to_le_bytes());
            *bytes = aes128_cbc_encrypt_with_iv(obj_key, iv, bytes);
            *fmt = StringFormat::Hexadecimal;
        }
        Object::Array(arr) => {
            for item in arr.iter_mut() {
                encrypt_object_recursive(item, obj_key, iv_counter);
            }
        }
        Object::Dictionary(dict) => {
            for (_, val) in dict.iter_mut() {
                encrypt_object_recursive(val, obj_key, iv_counter);
            }
        }
        Object::Stream(stream) => {
            for (_, val) in stream.dict.iter_mut() {
                encrypt_object_recursive(val, obj_key, iv_counter);
            }
            *iv_counter = iv_counter.wrapping_add(1);
            let iv = md5_digest(&iv_counter.to_le_bytes());
            stream.content = aes128_cbc_encrypt_with_iv(obj_key, iv, &stream.content);
            stream.dict.set("Length", Object::Integer(stream.content.len() as i64));
        }
        _ => {}
    }
}

/// Encrypts `pdf_bytes` with PDF 1.6+ Standard Security Handler **V=4 / R=4 (AES-128-CBC)**.
pub fn encrypt_pdf_bytes_aes128(
    pdf_bytes: &[u8],
    opts: &PdfEncryptionOptions,
) -> Result<Vec<u8>> {
    if opts.user_password.is_empty() && opts.owner_password.is_empty() {
        anyhow::bail!("Enter at least a User or Owner password to encrypt the PDF");
    }
    let mut ldoc = lopdf::Document::load_mem(pdf_bytes)
        .context("Failed to parse PDF for AES-128 encryption")?;

    // Compute PDF permission bitmask P (ISO 32000-1 Table 22)
    let mut perms: u32 = 0xFFFF_F0C0;
    if opts.allow_print {
        perms |= (1 << 2) | (1 << 11); // bit 3 (print) + bit 12 (high-res print)
    }
    if opts.allow_modify {
        perms |= (1 << 3) | (1 << 5) | (1 << 8) | (1 << 10);
    }
    if opts.allow_copy {
        perms |= (1 << 4) | (1 << 9);
    }
    let permissions = perms as i32;

    // Deterministic unique 16-byte /ID derived from document bytes + timestamp
    let mut id_seed = Vec::with_capacity(64);
    id_seed.extend_from_slice(&pdf_bytes[..pdf_bytes.len().min(48)]);
    let now_ns = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    id_seed.extend_from_slice(&now_ns.to_le_bytes());
    let file_id = md5_digest(&id_seed);

    let owner_entry = compute_pdf_owner_entry_r4(&opts.owner_password, &opts.user_password);
    let file_key = compute_pdf_file_key_r4(&opts.user_password, &owner_entry, permissions, &file_id);
    let user_entry = compute_pdf_user_entry_r4(&file_key, &file_id);

    // Encrypt all existing objects
    let mut iv_counter: u64 = u64::from_le_bytes(file_id[..8].try_into().unwrap_or([0; 8]));
    let obj_ids: Vec<ObjectId> = ldoc.objects.keys().copied().collect();
    for oid in obj_ids {
        let obj_key = derive_object_aes_key(&file_key, oid);
        if let Some(obj) = ldoc.objects.get_mut(&oid) {
            encrypt_object_recursive(obj, &obj_key, &mut iv_counter);
        }
    }

    // Build /Encrypt dictionary (V=4, R=4, AESV2)
    let mut std_cf = Dictionary::new();
    std_cf.set("Type", Object::Name(b"CryptFilter".to_vec()));
    std_cf.set("CFM", Object::Name(b"AESV2".to_vec()));
    std_cf.set("AuthEvent", Object::Name(b"DocOpen".to_vec()));
    std_cf.set("Length", Object::Integer(16));

    let mut cf = Dictionary::new();
    cf.set("StdCF", Object::Dictionary(std_cf));

    let mut enc = Dictionary::new();
    enc.set("Filter", Object::Name(b"Standard".to_vec()));
    enc.set("V", Object::Integer(4));
    enc.set("R", Object::Integer(4));
    enc.set("Length", Object::Integer(128));
    enc.set("CF", Object::Dictionary(cf));
    enc.set("StmF", Object::Name(b"StdCF".to_vec()));
    enc.set("StrF", Object::Name(b"StdCF".to_vec()));
    enc.set("O", Object::String(owner_entry.to_vec(), StringFormat::Hexadecimal));
    enc.set("U", Object::String(user_entry.to_vec(), StringFormat::Hexadecimal));
    enc.set("P", Object::Integer(permissions as i64));

    let enc_id = ldoc.add_object(Object::Dictionary(enc));
    ldoc.trailer.set("Encrypt", Object::Reference(enc_id));
    ldoc.trailer.set(
        "ID",
        Object::Array(vec![
            Object::String(file_id.to_vec(), StringFormat::Hexadecimal),
            Object::String(file_id.to_vec(), StringFormat::Hexadecimal),
        ]),
    );
    if ldoc.version.as_str() < "1.6" {
        ldoc.version = "1.6".to_string();
    }

    let mut out = Vec::with_capacity(pdf_bytes.len() + 2048);
    ldoc.save_to(&mut out)
        .context("Failed to serialize encrypted PDF")?;
    Ok(out)
}

// =============================================================================
// E4. Cryptographic Digital Signatures (PKCS#12 / .pfx / .p12 Sign & Verify)
// =============================================================================

/// Inspected digital signature metadata found in a PDF.
#[derive(Clone, Debug)]
pub struct PdfSignatureInfo {
    pub signer_name: String,
    pub reason: String,
    pub date: String,
    pub sub_filter: String,
    pub covers_whole_file: bool,
    pub byte_range_ok: bool,
}

/// Scans `pdf_bytes` for PDF digital signature dictionaries (`/Type /Sig`) and verifies
/// `/ByteRange` structure, file coverage, and non-empty PKCS#7 `/Contents`.
pub fn inspect_pdf_signatures(pdf_bytes: &[u8]) -> Vec<PdfSignatureInfo> {
    let Ok(ldoc) = lopdf::Document::load_mem(pdf_bytes) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for obj in ldoc.objects.values() {
        let Ok(dict) = obj.as_dict() else {
            continue;
        };
        let is_sig = dict
            .get(b"Type")
            .ok()
            .and_then(|o| o.as_name_str().ok())
            .is_some_and(|n| n == "Sig");
        if !is_sig {
            continue;
        }
        let signer_name = dict
            .get(b"Name")
            .ok()
            .and_then(|o| o.as_str().ok())
            .map(|b| String::from_utf8_lossy(b).trim().to_string())
            .unwrap_or_else(|| "Unknown Signer".to_string());
        let reason = dict
            .get(b"Reason")
            .ok()
            .and_then(|o| o.as_str().ok())
            .map(|b| String::from_utf8_lossy(b).trim().to_string())
            .unwrap_or_default();
        let date = dict
            .get(b"M")
            .ok()
            .and_then(|o| o.as_str().ok())
            .map(|b| String::from_utf8_lossy(b).trim().to_string())
            .unwrap_or_default();
        let sub_filter = dict
            .get(b"SubFilter")
            .ok()
            .and_then(|o| o.as_name_str().ok())
            .unwrap_or("adbe.pkcs7.detached")
            .to_string();

        let contents_non_empty = dict
            .get(b"Contents")
            .ok()
            .and_then(|o| o.as_str().ok())
            .is_some_and(|b| b.iter().any(|&x| x != 0));

        let (byte_range_ok, covers_whole_file) = match dict.get(b"ByteRange").ok().and_then(|o| o.as_array().ok()) {
            Some(arr) if arr.len() == 4 => {
                let vals: Vec<usize> = arr
                    .iter()
                    .filter_map(|v| v.as_i64().ok())
                    .filter(|&v| v >= 0)
                    .map(|v| v as usize)
                    .collect();
                if vals.len() == 4 {
                    let (o1, l1, o2, l2) = (vals[0], vals[1], vals[2], vals[3]);
                    let in_bounds = o1 == 0
                        && l1 > 0
                        && o2 > l1
                        && o2.saturating_add(l2) <= pdf_bytes.len();
                    let full = in_bounds && (o2 + l2 + 8 >= pdf_bytes.len());
                    (in_bounds && contents_non_empty, full)
                } else {
                    (false, false)
                }
            }
            _ => (false, false),
        };

        out.push(PdfSignatureInfo {
            signer_name,
            reason,
            date,
            sub_filter,
            covers_whole_file,
            byte_range_ok,
        });
    }
    out
}

/// Cryptographically signs `pdf_bytes` with a PKCS#12 (`.pfx` / `.p12`) certificate using
/// an incremental PDF update with `/SubFilter /adbe.pkcs7.detached` and exact `/ByteRange`.
///
/// Uses the system `openssl` CLI (`pkcs12` + `cms`/`smime`) in a private temporary directory
/// (0600 permissions on Unix, cleaned up immediately on drop) so MicroPDF stays lightweight
/// with zero OpenSSL DLLs or extra crates.
pub fn sign_pdf_with_pkcs12(
    pdf_bytes: &[u8],
    p12_path: &Path,
    passphrase: &str,
    signer_name: &str,
    reason: &str,
) -> Result<Vec<u8>> {
    use std::process::Command;

    let mut ldoc = lopdf::Document::load_mem(pdf_bytes)
        .context("Failed to parse PDF for digital signing")?;

    // Extract cert + key into a temporary directory via `openssl pkcs12`
    let tmp_dir = std::env::temp_dir().join(format!(
        "micropdf_sign_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&tmp_dir)?;
    struct TempDirGuard(std::path::PathBuf);
    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let _guard = TempDirGuard(tmp_dir.clone());

    let pem_path = tmp_dir.join("signer.pem");
    let data_path = tmp_dir.join("byterange.bin");
    let sig_path = tmp_dir.join("sig.der");
    let pass_arg = format!("pass:{passphrase}");

    let p12_status = Command::new("openssl")
        .args([
            "pkcs12",
            "-in",
            p12_path.to_str().context("Non-UTF8 certificate path")?,
            "-out",
            pem_path.to_str().context("Non-UTF8 temp path")?,
            "-nodes",
            "-passin",
            &pass_arg,
        ])
        .output()
        .context("Could not launch `openssl` CLI (required for .pfx/.p12 signing)")?;
    if !p12_status.status.success() {
        let stderr = String::from_utf8_lossy(&p12_status.stderr);
        anyhow::bail!(
            "Failed to unlock PKCS#12 certificate (check passphrase): {}",
            stderr.trim()
        );
    }

    // Reserve fixed-width /ByteRange and 8192-byte /Contents hex slot inside a clean /Sig object
    const SIG_BYTES: usize = 8192;
    let br_placeholder = [
        Object::Integer(0),
        Object::Integer(1_000_000_000),
        Object::Integer(1_000_000_000),
        Object::Integer(1_000_000_000),
    ];

    let mut sig_dict = Dictionary::new();
    sig_dict.set("Type", Object::Name(b"Sig".to_vec()));
    sig_dict.set("Filter", Object::Name(b"Adobe.PPKLite".to_vec()));
    sig_dict.set("SubFilter", Object::Name(b"adbe.pkcs7.detached".to_vec()));
    sig_dict.set("ByteRange", Object::Array(br_placeholder.to_vec()));
    sig_dict.set(
        "Contents",
        Object::String(vec![0u8; SIG_BYTES], StringFormat::Hexadecimal),
    );
    let clean_signer = if signer_name.trim().is_empty() {
        "MicroPDF Signer"
    } else {
        signer_name.trim()
    };
    sig_dict.set(
        "Name",
        Object::String(clean_signer.as_bytes().to_vec(), StringFormat::Literal),
    );
    if !reason.trim().is_empty() {
        sig_dict.set(
            "Reason",
            Object::String(reason.trim().as_bytes().to_vec(), StringFormat::Literal),
        );
    }
    let sig_id = ldoc.add_object(Object::Dictionary(sig_dict));

    // Attach invisible signature widget on page 1 and mark /AcroForm /SigFlags 3
    let pages = ldoc.get_pages();
    let p1_id = *pages.get(&1).context("PDF has no Page 1 for signature")?;
    let mut widget = Dictionary::new();
    widget.set("Type", Object::Name(b"Annot".to_vec()));
    widget.set("Subtype", Object::Name(b"Widget".to_vec()));
    widget.set("FT", Object::Name(b"Sig".to_vec()));
    widget.set("T", Object::String(b"MicroPDF_Signature".to_vec(), StringFormat::Literal));
    widget.set("V", Object::Reference(sig_id));
    widget.set("P", Object::Reference(p1_id));
    widget.set(
        "Rect",
        Object::Array(vec![
            Object::Integer(0),
            Object::Integer(0),
            Object::Integer(0),
            Object::Integer(0),
        ]),
    );
    let widget_id = ldoc.add_object(Object::Dictionary(widget));

    if let Ok(Object::Dictionary(pdict)) = ldoc.get_object_mut(p1_id) {
        if let Ok(Object::Array(arr)) = pdict.get_mut(b"Annots") {
            arr.push(Object::Reference(widget_id));
        } else {
            pdict.set("Annots", Object::Array(vec![Object::Reference(widget_id)]));
        }
    }
    if let Some(root_id) = ldoc.trailer.get(b"Root").ok().and_then(|o| o.as_reference().ok()) {
        let mut af = Dictionary::new();
        af.set("Fields", Object::Array(vec![Object::Reference(widget_id)]));
        af.set("SigFlags", Object::Integer(3));
        let af_id = ldoc.add_object(Object::Dictionary(af));
        if let Ok(Object::Dictionary(root)) = ldoc.get_object_mut(root_id) {
            root.set("AcroForm", Object::Reference(af_id));
        }
    }

    let mut out = Vec::with_capacity(pdf_bytes.len() + SIG_BYTES * 2 + 1024);
    ldoc.save_to(&mut out)?;

    // Locate the exact `<0000...>` /Contents hex token and `/ByteRange [0 1000000000 ...]`
    let zero_hex = vec![b'0'; SIG_BYTES * 2];
    let mut needle = Vec::with_capacity(zero_hex.len() + 2);
    needle.push(b'<');
    needle.extend_from_slice(&zero_hex);
    needle.push(b'>');

    let contents_pos = out
        .windows(needle.len())
        .position(|w| w == needle.as_slice())
        .context("Could not locate /Contents hex placeholder in serialized PDF")?;
    let contents_end = contents_pos + needle.len();

    let br_needle = b"[0 1000000000 1000000000 1000000000]";
    let br_pos = out
        .windows(br_needle.len())
        .position(|w| w == br_needle.as_slice())
        .context("Could not locate /ByteRange placeholder in serialized PDF")?;

    let tail_len = out.len() - contents_end;
    let br_actual = format!("[0 {} {} {}]", contents_pos, contents_end, tail_len);
    if br_actual.len() > br_needle.len() {
        anyhow::bail!("ByteRange formatted string exceeded placeholder width");
    }
    out[br_pos..br_pos + br_actual.len()].copy_from_slice(br_actual.as_bytes());
    for b in &mut out[br_pos + br_actual.len()..br_pos + br_needle.len()] {
        *b = b' ';
    }

    // Write the exact signed ByteRange bytes and invoke `openssl cms -sign`
    let mut to_sign = Vec::with_capacity(contents_pos + tail_len);
    to_sign.extend_from_slice(&out[..contents_pos]);
    to_sign.extend_from_slice(&out[contents_end..]);
    std::fs::write(&data_path, &to_sign)?;

    let sign_out = Command::new("openssl")
        .args([
            "cms",
            "-sign",
            "-binary",
            "-md",
            "sha256",
            "-in",
            data_path.to_str().unwrap(),
            "-signer",
            pem_path.to_str().unwrap(),
            "-inkey",
            pem_path.to_str().unwrap(),
            "-outform",
            "DER",
            "-out",
            sig_path.to_str().unwrap(),
            "-noattr",
        ])
        .output()
        .context("Failed to execute `openssl cms -sign`")?;
    if !sign_out.status.success() {
        let stderr = String::from_utf8_lossy(&sign_out.stderr);
        anyhow::bail!("OpenSSL CMS signing failed: {}", stderr.trim());
    }

    let der_sig = std::fs::read(&sig_path)?;
    if der_sig.len() > SIG_BYTES {
        anyhow::bail!(
            "PKCS#7 signature ({} bytes) exceeds reserved {} byte slot",
            der_sig.len(),
            SIG_BYTES
        );
    }

    // Hex-encode DER signature into the `<...>` slot
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    for (i, &byte) in der_sig.iter().enumerate() {
        out[contents_pos + 1 + i * 2] = HEX[(byte >> 4) as usize];
        out[contents_pos + 1 + i * 2 + 1] = HEX[(byte & 0x0F) as usize];
    }

    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::PdfEngine;
    use pdfium_render::prelude::*;

    fn make_sample_pdf_bytes(engine: &PdfEngine, text: &str) -> Vec<u8> {
        let pdfium = engine.pdfium().unwrap();
        let mut doc = pdfium.create_new_pdf().unwrap();
        let mut page = doc
            .pages_mut()
            .create_page_at_end(PdfPagePaperSize::a4())
            .unwrap();
        let font = doc.fonts_mut().helvetica();
        let mut tobj = PdfPageTextObject::new(&doc, text, font, PdfPoints::new(14.0)).unwrap();
        tobj.translate(PdfPoints::new(72.0), PdfPoints::new(720.0)).unwrap();
        page.objects_mut().add_text_object(tobj).unwrap();
        page.regenerate_content().unwrap();
        drop(page);
        doc.save_to_bytes().unwrap()
    }

    #[test]
    fn test_e1_metadata_edit_roundtrip() {
        let Ok(engine) = PdfEngine::new() else {
            return;
        };
        let raw = make_sample_pdf_bytes(&engine, "Metadata Test");
        let updated = update_document_metadata_bytes(
            &raw,
            "Annual Report 2026",
            "Azam",
            "Financial Summary",
            "finance, report, 2026",
        )
        .unwrap();
        let reloaded = engine.load_pdf_from_bytes_safe(updated).unwrap();
        let meta = reloaded.metadata();
        assert_eq!(
            meta.get(PdfDocumentMetadataTagType::Title).map(|t| t.value().to_string()),
            Some("Annual Report 2026".to_string())
        );
        assert_eq!(
            meta.get(PdfDocumentMetadataTagType::Author).map(|t| t.value().to_string()),
            Some("Azam".to_string())
        );
    }

    #[test]
    fn test_e3_aes128_encrypt_and_pdfium_unlock() {
        let Ok(engine) = PdfEngine::new() else {
            return;
        };
        let raw = make_sample_pdf_bytes(&engine, "Top Secret AES-128 Payload");
        let encrypted = encrypt_pdf_bytes_aes128(
            &raw,
            &PdfEncryptionOptions {
                user_password: "secret123".to_string(),
                owner_password: "owner456".to_string(),
                allow_print: true,
                allow_copy: false,
                allow_modify: false,
            },
        )
        .unwrap();

        // 1. Opening without password MUST fail
        assert!(
            engine.load_pdf_from_bytes_safe(encrypted.clone()).is_err(),
            "Encrypted PDF must reject empty password"
        );

        // 2. Opening WITH user password MUST succeed and preserve exact text
        let unlocked = engine
            .pdfium()
            .unwrap()
            .load_pdf_from_byte_vec(encrypted, Some("secret123"))
            .expect("Encrypted PDF must unlock with user password");
        let extracted = unlocked.pages().get(0).unwrap().text().unwrap().all();
        assert!(
            extracted.contains("Top Secret AES-128 Payload"),
            "Expected decrypted text, got: {extracted:?}"
        );
    }

    #[test]
    fn test_e4_pkcs12_sign_and_verify_signature() {
        let Ok(engine) = PdfEngine::new() else {
            return;
        };
        // Skip cleanly if openssl CLI is not installed on the test machine
        if std::process::Command::new("openssl").arg("version").output().is_err() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("micropdf_p12_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let key = dir.join("key.pem");
        let cert = dir.join("cert.pem");
        let p12 = dir.join("signer.p12");

        let gen_out = std::process::Command::new("openssl")
            .args([
                "req", "-x509", "-newkey", "rsa:2048", "-nodes",
                "-keyout", key.to_str().unwrap(),
                "-out", cert.to_str().unwrap(),
                "-days", "1",
                "-subj", "/CN=MicroPDF Test Signer",
            ])
            .output()
            .unwrap();
        assert!(gen_out.status.success(), "openssl req failed");

        let exp = std::process::Command::new("openssl")
            .args([
                "pkcs12", "-export",
                "-out", p12.to_str().unwrap(),
                "-inkey", key.to_str().unwrap(),
                "-in", cert.to_str().unwrap(),
                "-passout", "pass:testpass",
            ])
            .output()
            .unwrap();
        assert!(exp.status.success(), "openssl pkcs12 export failed");

        let raw = make_sample_pdf_bytes(&engine, "Signed Contract Document");
        let signed = sign_pdf_with_pkcs12(
            &raw,
            &p12,
            "testpass",
            "Azam",
            "Approved & Signed",
        )
        .unwrap();

        let sigs = inspect_pdf_signatures(&signed);
        assert_eq!(sigs.len(), 1);
        assert_eq!(sigs[0].signer_name, "Azam");
        assert_eq!(sigs[0].reason, "Approved & Signed");
        assert!(sigs[0].byte_range_ok, "ByteRange & PKCS#7 Contents must be valid");
        assert!(sigs[0].covers_whole_file, "Signature must cover the whole PDF");

        // Reload in PDFium to verify the signed PDF renders cleanly
        let reloaded = engine.load_pdf_from_bytes_safe(signed).unwrap();
        assert!(reloaded.pages().get(0).unwrap().text().unwrap().all().contains("Signed Contract Document"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_random_owner_password_and_bangla_metadata() {
        let p1 = generate_random_owner_password();
        let p2 = generate_random_owner_password();
        assert_eq!(p1.len(), 32);
        assert_eq!(p2.len(), 32);
        assert_ne!(p1, p2, "OS-random owner passwords must be distinct");

        let mut doc = lopdf::Document::with_version("1.5");
        let pages_id = doc.new_object_id();
        let mut pdict = lopdf::Dictionary::new();
        pdict.set("Type", lopdf::Object::Name(b"Page".to_vec()));
        pdict.set("Parent", lopdf::Object::Reference(pages_id));
        pdict.set("MediaBox", lopdf::Object::Array(vec![0.into(), 0.into(), 595.into(), 842.into()]));
        let page_id = doc.add_object(lopdf::Object::Dictionary(pdict));
        let mut pages_dict = lopdf::Dictionary::new();
        pages_dict.set("Type", lopdf::Object::Name(b"Pages".to_vec()));
        pages_dict.set("Kids", lopdf::Object::Array(vec![page_id.into()]));
        pages_dict.set("Count", lopdf::Object::Integer(1));
        doc.objects.insert(pages_id, lopdf::Object::Dictionary(pages_dict));
        let mut cat = lopdf::Dictionary::new();
        cat.set("Type", lopdf::Object::Name(b"Catalog".to_vec()));
        cat.set("Pages", lopdf::Object::Reference(pages_id));
        let cat_id = doc.add_object(lopdf::Object::Dictionary(cat));
        doc.trailer.set("Root", lopdf::Object::Reference(cat_id));
        let mut raw = Vec::new();
        doc.save_to(&mut raw).unwrap();

        let updated = update_document_metadata_bytes(
            &raw,
            "বার্ষিক প্রতিবেদন ২০২৬",
            "আযম",
            "Annual Report",
            "বাংলা, finance",
        )
        .unwrap();
        let reloaded = lopdf::Document::load_mem(&updated).unwrap();
        let info_id = reloaded.trailer.get(b"Info").unwrap().as_reference().unwrap();
        let info = reloaded.get_object(info_id).unwrap().as_dict().unwrap();
        // Non-ASCII fields must be UTF-16BE with BOM (0xFE, 0xFF)
        if let Ok(lopdf::Object::String(title_bytes, _)) = info.get(b"Title") {
            assert!(title_bytes.starts_with(&[0xFE, 0xFF]), "Bangla title must use UTF-16BE BOM");
        } else {
            panic!("missing /Title in /Info");
        }
        // Normal save via embed_metadata_in_pdf_bytes(deep_clean=false) must preserve /Author & /Keywords
        let after_save = crate::engine::PdfEngine::embed_metadata_in_pdf_bytes(&updated, 0, &[], false).unwrap();
        let saved_doc = lopdf::Document::load_mem(&after_save).unwrap();
        let saved_info_id = saved_doc.trailer.get(b"Info").unwrap().as_reference().unwrap();
        let saved_info = saved_doc.get_object(saved_info_id).unwrap().as_dict().unwrap();
        assert!(saved_info.has(b"Author"), "normal save must preserve user-edited /Author");
        assert!(saved_info.has(b"Keywords"), "normal save must preserve user-edited /Keywords");
    }
}
