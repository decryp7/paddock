//! Minisign signatures in the prehashed (`ED`) form, as `tauri signer sign` writes them and `paddock_updater::signature::verify_file`
//! reads them, for the Windows tests of `apply-update` (`tests/vm/windows.rs`): a throw-away key signs the fake installer, so no private
//! key is kept. Test support only; the program never signs. The tests of this module check every signature against `verify_file`.
//!
//! BLAKE2b-512 (RFC 7693) is written out here because the family's lockfiles hold no BLAKE2 crate (`minisign-verify` has a private copy);
//! Ed25519 is `ring`'s, the family's crypto provider.

use ring::rand::{SecureRandom, SystemRandom};
use ring::signature::{Ed25519KeyPair, KeyPair};

const IV: [u64; 8] = [
    0x6a09e667f3bcc908,
    0xbb67ae8584caa73b,
    0x3c6ef372fe94f82b,
    0xa54ff53a5f1d36f1,
    0x510e527fade682d1,
    0x9b05688c2b3e6c1f,
    0x1f83d9abfb41bd6b,
    0x5be0cd19137e2179,
];

const SIGMA: [[usize; 16]; 10] = [
    [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15],
    [14, 10, 4, 8, 9, 15, 13, 6, 1, 12, 0, 2, 11, 7, 5, 3],
    [11, 8, 12, 0, 5, 2, 15, 13, 10, 14, 3, 6, 7, 1, 9, 4],
    [7, 9, 3, 1, 13, 12, 11, 14, 2, 6, 5, 10, 4, 0, 15, 8],
    [9, 0, 5, 7, 2, 4, 10, 15, 14, 1, 11, 12, 6, 8, 3, 13],
    [2, 12, 6, 10, 0, 11, 8, 3, 4, 13, 7, 5, 15, 14, 1, 9],
    [12, 5, 1, 15, 14, 13, 4, 10, 0, 7, 6, 3, 9, 2, 8, 11],
    [13, 11, 7, 14, 12, 1, 3, 9, 5, 0, 15, 4, 8, 6, 2, 10],
    [6, 15, 14, 9, 11, 3, 0, 8, 12, 2, 13, 7, 1, 4, 10, 5],
    [10, 2, 8, 4, 7, 6, 1, 5, 15, 11, 9, 14, 3, 12, 13, 0],
];

fn compress(h: &mut [u64; 8], block: &[u8; 128], t: u128, last: bool) {
    let mut m = [0u64; 16];
    for (i, w) in m.iter_mut().enumerate() {
        *w = u64::from_le_bytes(block[i * 8..i * 8 + 8].try_into().unwrap());
    }
    let mut v = [0u64; 16];
    v[..8].copy_from_slice(h);
    v[8..].copy_from_slice(&IV);
    v[12] ^= t as u64;
    v[13] ^= (t >> 64) as u64;
    if last {
        v[14] = !v[14];
    }
    fn g(v: &mut [u64; 16], a: usize, b: usize, c: usize, d: usize, x: u64, y: u64) {
        v[a] = v[a].wrapping_add(v[b]).wrapping_add(x);
        v[d] = (v[d] ^ v[a]).rotate_right(32);
        v[c] = v[c].wrapping_add(v[d]);
        v[b] = (v[b] ^ v[c]).rotate_right(24);
        v[a] = v[a].wrapping_add(v[b]).wrapping_add(y);
        v[d] = (v[d] ^ v[a]).rotate_right(16);
        v[c] = v[c].wrapping_add(v[d]);
        v[b] = (v[b] ^ v[c]).rotate_right(63);
    }
    for round in 0..12 {
        let s = &SIGMA[round % 10];
        g(&mut v, 0, 4, 8, 12, m[s[0]], m[s[1]]);
        g(&mut v, 1, 5, 9, 13, m[s[2]], m[s[3]]);
        g(&mut v, 2, 6, 10, 14, m[s[4]], m[s[5]]);
        g(&mut v, 3, 7, 11, 15, m[s[6]], m[s[7]]);
        g(&mut v, 0, 5, 10, 15, m[s[8]], m[s[9]]);
        g(&mut v, 1, 6, 11, 12, m[s[10]], m[s[11]]);
        g(&mut v, 2, 7, 8, 13, m[s[12]], m[s[13]]);
        g(&mut v, 3, 4, 9, 14, m[s[14]], m[s[15]]);
    }
    for i in 0..8 {
        h[i] ^= v[i] ^ v[i + 8];
    }
}

/// BLAKE2b with a 64-byte output and no key.
pub fn blake2b_512(data: &[u8]) -> [u8; 64] {
    let mut h = IV;
    h[0] ^= 0x0101_0000 ^ 64;
    let mut offset: u128 = 0;
    let mut rest = data;
    // The last block (possibly the only one, possibly empty) is compressed with the final flag; every block before it is full.
    while rest.len() > 128 {
        offset += 128;
        compress(&mut h, rest[..128].try_into().unwrap(), offset, false);
        rest = &rest[128..];
    }
    let mut block = [0u8; 128];
    block[..rest.len()].copy_from_slice(rest);
    offset += rest.len() as u128;
    compress(&mut h, &block, offset, true);
    let mut out = [0u8; 64];
    for (i, w) in h.iter().enumerate() {
        out[i * 8..i * 8 + 8].copy_from_slice(&w.to_le_bytes());
    }
    out
}

/// A throw-away signing key: Ed25519 plus the 8-byte minisign key id.
pub struct SigningKey {
    id: [u8; 8],
    seed: [u8; 32],
    pair: Ed25519KeyPair,
}

impl SigningKey {
    /// From the key id and the Ed25519 seed.
    pub fn from_parts(id: [u8; 8], seed: [u8; 32]) -> Result<SigningKey, String> {
        let pair = Ed25519KeyPair::from_seed_unchecked(&seed)
            .map_err(|e| format!("the signing seed is not usable: {e}"))?;
        Ok(SigningKey { id, seed, pair })
    }

    /// A new random key.
    pub fn generate() -> Result<SigningKey, String> {
        let rng = SystemRandom::new();
        let mut bytes = [0u8; 40];
        rng.fill(&mut bytes)
            .map_err(|_| "the system has no random numbers".to_string())?;
        SigningKey::from_parts(
            bytes[..8].try_into().unwrap(),
            bytes[8..].try_into().unwrap(),
        )
    }

    /// The key as the one line `make-key` keeps in its folder: 40 bytes in hex (id then seed).
    pub fn to_line(&self) -> String {
        self.id
            .iter()
            .chain(self.seed.iter())
            .map(|b| format!("{b:02x}"))
            .collect()
    }

    /// The inverse of [`SigningKey::to_line`].
    pub fn from_line(line: &str) -> Result<SigningKey, String> {
        let line = line.trim();
        if line.len() != 80 || !line.is_ascii() {
            return Err("the key file is not 80 hex digits".into());
        }
        let mut bytes = [0u8; 40];
        for (i, b) in bytes.iter_mut().enumerate() {
            *b = u8::from_str_radix(&line[i * 2..i * 2 + 2], 16)
                .map_err(|_| "the key file is not hex".to_string())?;
        }
        SigningKey::from_parts(
            bytes[..8].try_into().unwrap(),
            bytes[8..].try_into().unwrap(),
        )
    }

    /// The public key in Tauri's text form: the base64 of a minisign `.pub` file (what `PADDOCK_SETUP_UPDATE_KEY` holds).
    pub fn public_text(&self) -> String {
        let mut raw = b"Ed".to_vec();
        raw.extend_from_slice(&self.id);
        raw.extend_from_slice(self.pair.public_key().as_ref());
        let shown: String = self.id.iter().rev().map(|b| format!("{b:02X}")).collect();
        b64(format!(
            "untrusted comment: minisign public key: {shown}\n{}\n",
            b64(raw)
        )
        .as_bytes())
    }

    /// The signature text the app passes (base64 of the minisign signature file) of `data`, with `trusted_comment`
    /// (`timestamp:<unix>\tfile:<name>\tversion:<v>`: `apply-update` binds the product through `file:` and the version through `version:`).
    pub fn sign(&self, data: &[u8], trusted_comment: &str) -> String {
        let sig = self.pair.sign(&blake2b_512(data));
        let mut global_message = sig.as_ref().to_vec();
        global_message.extend_from_slice(trusted_comment.as_bytes());
        let global = self.pair.sign(&global_message);
        let mut body = b"ED".to_vec();
        body.extend_from_slice(&self.id);
        body.extend_from_slice(sig.as_ref());
        b64(format!(
            "untrusted comment: signature from tauri secret key\n{}\ntrusted comment: {trusted_comment}\n{}\n",
            b64(body),
            b64(global.as_ref())
        )
        .as_bytes())
    }
}

/// The trusted comment of a Tauri signature for an installer file name and a version.
pub fn comment(file: &str, version: &str) -> String {
    format!("timestamp:1\tfile:{file}\tversion:{version}")
}

/// The installer name Tauri's NSIS bundle gives: `<product>_<version>_x64-setup.exe`.
pub fn installer_name(product: &str, version: &str) -> String {
    format!("{product}_{version}_x64-setup.exe")
}

fn b64(bytes: impl AsRef<[u8]>) -> String {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode(bytes)
}
