//! The standard security handler of the reference's PDF module: RC4 and
//! AES with the file key `DecryptInit` derives from an empty password.

use aes::cipher::{Array, BlockCipherDecrypt, BlockCipherEncrypt, KeyInit};
use aes::{Aes128, Aes192, Aes256};
use md5::{Digest, Md5};
use sha2::{Sha256, Sha384, Sha512};

const PAD: [u8; 32] = [
    0x28, 0xBF, 0x4E, 0x5E, 0x4E, 0x75, 0x8A, 0x41, 0x64, 0x00, 0x4E, 0x56, 0xFF, 0xFA, 0x01, 0x08,
    0x2E, 0x2E, 0x00, 0xB6, 0xD0, 0x68, 0x3E, 0x80, 0x2F, 0x0C, 0xA9, 0xFE, 0x64, 0x53, 0x69, 0x7A,
];

pub(super) fn rc4(data: &mut [u8], key: &[u8]) {
    let mut state: [u8; 256] = std::array::from_fn(|index| index as u8);
    let mut j = 0u8;
    for i in 0..256 {
        j = j.wrapping_add(state[i]).wrapping_add(key[i % key.len()]);
        state.swap(i, usize::from(j));
    }
    let (mut x, mut y) = (0u8, 0u8);
    for byte in data {
        x = x.wrapping_add(1);
        y = y.wrapping_add(state[usize::from(x)]);
        state.swap(usize::from(x), usize::from(y));
        let at = state[usize::from(x)].wrapping_add(state[usize::from(y)]);
        *byte ^= state[usize::from(at)];
    }
}

enum Cipher {
    A128(Aes128),
    A192(Aes192),
    A256(Aes256),
}

impl Cipher {
    fn new(key: &[u8]) -> Result<Self, String> {
        match key.len() {
            16 => Ok(Self::A128(Aes128::new_from_slice(key).expect("16 bytes"))),
            24 => Ok(Self::A192(Aes192::new_from_slice(key).expect("24 bytes"))),
            32 => Ok(Self::A256(Aes256::new_from_slice(key).expect("32 bytes"))),
            len => Err(format!("Invalid AES key length ({len})")),
        }
    }

    fn encrypt(&self, block: &mut [u8]) {
        let block: &mut Array<u8, _> = block.try_into().expect("16-byte block");
        match self {
            Self::A128(cipher) => cipher.encrypt_block(block),
            Self::A192(cipher) => cipher.encrypt_block(block),
            Self::A256(cipher) => cipher.encrypt_block(block),
        }
    }

    fn decrypt(&self, block: &mut [u8]) {
        let block: &mut Array<u8, _> = block.try_into().expect("16-byte block");
        match self {
            Self::A128(cipher) => cipher.decrypt_block(block),
            Self::A192(cipher) => cipher.decrypt_block(block),
            Self::A256(cipher) => cipher.decrypt_block(block),
        }
    }
}

/// CBC encryption with the IV first and padding bytes holding the pad
/// length, like the reference's `AES::Crypt`. The reference draws a random
/// IV; this one is derived from the key and the data, so the same input
/// always gives the same file.
pub(super) fn aes_encrypt(data: &mut Vec<u8>, key: &[u8]) -> Result<(), String> {
    let cipher = Cipher::new(key)?;
    let mut iv = [0u8; 16];
    iv.copy_from_slice(
        &Md5::new()
            .chain_update(key)
            .chain_update(&data[..])
            .finalize(),
    );
    let pad = 16 - data.len() % 16;
    data.extend(std::iter::repeat_n(pad as u8, pad));
    let mut previous = iv;
    for block in data.chunks_mut(16) {
        for (byte, chain) in block.iter_mut().zip(previous) {
            *byte ^= chain;
        }
        cipher.encrypt(block);
        previous.copy_from_slice(block);
    }
    data.splice(0..0, iv);
    Ok(())
}

/// CBC decryption of IV plus ciphertext; `pad` removes the padding.
pub(super) fn aes_decrypt(data: &mut Vec<u8>, key: &[u8], pad: bool) -> Result<(), String> {
    let cipher = Cipher::new(key)?;
    if !data.len().is_multiple_of(16) {
        return Err("Invalid AES ciphertext length".into());
    }
    if data.len() < 32 {
        data.clear();
        return Ok(());
    }
    let mut previous = [0u8; 16];
    previous.copy_from_slice(&data[..16]);
    data.drain(..16);
    for block in data.chunks_mut(16) {
        let mut saved = [0u8; 16];
        saved.copy_from_slice(block);
        cipher.decrypt(block);
        for (byte, chain) in block.iter_mut().zip(previous) {
            *byte ^= chain;
        }
        previous = saved;
    }
    if pad {
        let len = usize::from(*data.last().expect("a block"));
        if len > 16 {
            return Err("AES decryption error (invalid pad byte)".into());
        }
        data.truncate(data.len() - len);
    }
    Ok(())
}

/// Port of `GetHash` for revisions 5 and 6 (ISO 32000-2 algorithm 2.B).
fn hash(password: &[u8], salt: &[u8], vector: &[u8], revision: u32) -> Vec<u8> {
    let first = Sha256::new()
        .chain_update(password)
        .chain_update(salt)
        .chain_update(vector)
        .finalize()
        .to_vec();
    if revision == 5 {
        return first;
    }
    let mut h = first;
    let mut round = 0usize;
    let mut last = 0u8;
    while round < 64 || round < usize::from(last) + 32 {
        let mut input = Vec::new();
        for _ in 0..64 {
            input.extend_from_slice(password);
            input.extend_from_slice(&h);
            input.extend_from_slice(vector);
        }
        let cipher = Cipher::new(&h[..16]).expect("16 bytes");
        let mut previous = [0u8; 16];
        previous.copy_from_slice(&h[16..32]);
        for block in input.chunks_mut(16) {
            for (byte, chain) in block.iter_mut().zip(previous) {
                *byte ^= chain;
            }
            cipher.encrypt(block);
            previous.copy_from_slice(block);
        }
        let sum: u32 = input[..16].iter().map(|&byte| u32::from(byte)).sum();
        h = match sum % 3 {
            0 => Sha256::digest(&input).to_vec(),
            1 => Sha384::digest(&input).to_vec(),
            _ => Sha512::digest(&input).to_vec(),
        };
        last = *input.last().expect("blocks");
        round += 1;
    }
    h.truncate(32);
    h
}

/// The file key and the flags the reference keeps in its Encrypt hash.
#[derive(Clone, Debug)]
pub(super) struct Crypt {
    key: Vec<u8>,
    aes_v2: bool,
    pub(super) aes_v3: bool,
    /// `_meta`: whether Metadata streams are encrypted.
    pub(super) meta: bool,
    /// `_error`: the first en/decryption failure.
    pub(super) error: Option<String>,
}

impl Crypt {
    pub(super) fn is_aes(&self) -> bool {
        self.aes_v2 || self.aes_v3
    }

    pub(super) fn aes_v2(&self) -> bool {
        self.aes_v2
    }

    /// Port of `Crypt`: `extension` is the object reference that extends
    /// the key, or `none`.
    pub(super) fn apply(&mut self, data: &mut Vec<u8>, extension: &str, encrypt: bool) {
        let mut key = self.key.clone();
        if !self.aes_v3 {
            if extension != "none" {
                let Some((number, generation)) = object_numbers(extension) else {
                    self.error = Some("Invalid object reference for encryption".into());
                    return;
                };
                key.extend_from_slice(&(number as u32).to_le_bytes()[..3]);
                key.extend_from_slice(&(generation as u32).to_le_bytes()[..2]);
            }
            if self.aes_v2 {
                key.extend_from_slice(b"sAlT");
            }
            let len = key.len();
            key = Md5::digest(&key).to_vec();
            key.truncate(len.min(16));
        }
        if self.is_aes() {
            let result = if encrypt {
                aes_encrypt(data, &key)
            } else {
                aes_decrypt(data, &key, true)
            };
            if let Err(message) = result {
                self.error.get_or_insert(message);
            }
        } else {
            rc4(data, &key);
        }
    }
}

/// `/^(I\d+ )?(\d+) (\d+)/`
fn object_numbers(text: &str) -> Option<(u64, u64)> {
    let text = match text.strip_prefix('I') {
        Some(rest) => {
            let digits = rest.find(|ch: char| !ch.is_ascii_digit())?;
            if digits == 0 || !rest[digits..].starts_with(' ') {
                text
            } else {
                &rest[digits + 1..]
            }
        }
        None => text,
    };
    let mut parts = text.splitn(3, ' ');
    let number = parts.next()?;
    let generation = parts.next()?;
    let digits = |part: &str| -> Option<u64> {
        let end = part
            .find(|ch: char| !ch.is_ascii_digit())
            .unwrap_or(part.len());
        if end == 0 {
            return None;
        }
        part[..end].parse().ok()
    };
    if !number.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    Some((digits(number)?, digits(generation)?))
}

/// What `DecryptInit` reads from the Encrypt dictionary, already decoded.
pub(super) struct Encrypt<'a> {
    pub(super) version: u32,
    pub(super) revision: u32,
    pub(super) length: f64,
    pub(super) permissions: i64,
    pub(super) owner: &'a [u8],
    pub(super) user: &'a [u8],
    pub(super) owner_key: Option<&'a [u8]>,
    pub(super) user_key: Option<&'a [u8]>,
    pub(super) aes_v2: bool,
    pub(super) aes_v3: bool,
    pub(super) meta: bool,
}

/// The file key `DecryptInit` derives for an empty user or owner
/// password, or the reference's error.
pub(super) fn init(encrypt: &Encrypt<'_>, id: &[u8]) -> Result<Crypt, String> {
    let key = if encrypt.version < 5 {
        legacy_key(encrypt, id)
    } else {
        aes256_key(encrypt)
    }
    .ok_or("Document is password protected (use Password option)")??;
    Ok(Crypt {
        key,
        aes_v2: encrypt.aes_v2,
        aes_v3: encrypt.aes_v3,
        meta: encrypt.meta,
        error: None,
    })
}

/// Revisions 2 to 4: `None` when the empty password does not open it.
fn legacy_key(encrypt: &Encrypt<'_>, id: &[u8]) -> Option<Result<Vec<u8>, String>> {
    let mut key = PAD.to_vec();
    key.extend_from_slice(encrypt.owner);
    key.extend_from_slice(&(encrypt.permissions as u32).to_le_bytes());
    key.extend_from_slice(id);
    let mut repeat = 1;
    if encrypt.revision == 3 || encrypt.revision == 4 {
        if !encrypt.meta {
            key.extend_from_slice(&[0xff; 4]);
        }
        repeat += 50;
    }
    let len = if encrypt.version == 1 {
        5
    } else {
        if encrypt.length < 40.0 {
            return Some(Err("Bad Encrypt Length".into()));
        }
        (encrypt.length / 8.0) as usize
    };
    for _ in 0..repeat {
        key = Md5::digest(&key).to_vec();
        key.truncate(len);
    }
    let check = if encrypt.revision >= 3 {
        let mut data = Md5::new()
            .chain_update(PAD)
            .chain_update(id)
            .finalize()
            .to_vec();
        rc4(&mut data, &key);
        for round in 1..=19u8 {
            let key: Vec<u8> = key.iter().map(|&byte| byte ^ round).collect();
            rc4(&mut data, &key);
        }
        data.extend_from_slice(encrypt.user.get(16..).unwrap_or_default());
        data
    } else {
        let mut data = PAD.to_vec();
        rc4(&mut data, &key);
        data
    };
    (check == encrypt.user).then_some(Ok(key))
}

/// Revisions 5 and 6, trying the owner and then the user password.
fn aes256_key(encrypt: &Encrypt<'_>) -> Option<Result<Vec<u8>, String>> {
    let (owner, user) = (encrypt.owner, encrypt.user);
    if owner.len() < 48 || user.len() < 48 {
        return Some(Err("Invalid O or U Encrypt entries".into()));
    }
    let revision = encrypt.revision;
    let unlock = |salt: &[u8], vector: &[u8], wrapped: Option<&[u8]>| {
        let key = hash(b"", salt, vector, revision);
        let mut data = vec![0u8; 16];
        data.extend_from_slice(wrapped.unwrap_or_default());
        aes_decrypt(&mut data, &key, false).map(|()| data)
    };
    if hash(b"", &owner[32..40], &user[..48], revision) == owner[..32] {
        return Some(unlock(&owner[40..48], &user[..48], encrypt.owner_key));
    }
    if hash(b"", &user[32..40], b"", revision) == user[..32] {
        return Some(unlock(&user[40..48], b"", encrypt.user_key));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rc4_matches_the_test_vector() {
        let mut data = b"Plaintext".to_vec();
        rc4(&mut data, b"Key");
        assert_eq!(data, [0xBB, 0xF3, 0x16, 0xE8, 0xD9, 0x40, 0xAF, 0x0A, 0xD3]);
    }

    #[test]
    fn aes_round_trips() {
        let key = [7u8; 16];
        let mut data = b"metadata".to_vec();
        aes_encrypt(&mut data, &key).unwrap();
        assert_eq!(data.len(), 32);
        aes_decrypt(&mut data, &key, true).unwrap();
        assert_eq!(data, b"metadata");
    }

    #[test]
    fn reads_object_numbers() {
        assert_eq!(object_numbers("12 0 R"), Some((12, 0)));
        assert_eq!(object_numbers("12 3 obj"), Some((12, 3)));
        assert_eq!(object_numbers("I2 7 0 R"), Some((7, 0)));
        assert_eq!(object_numbers("none"), None);
    }
}
