//! The self-describing `.pdpw` header: magic, version, algorithm ids, salt,
//! nonce, KEM ciphertext, ephemeral public key.
//!
//! The header is authenticated as AEAD associated data. It is written first
//! and kept in memory so the exact bytes can be fed back to the AEAD on
//! decryption — a single changed byte anywhere in it must fail the tag check.

use ml_kem::Ciphertext;
use ml_kem::array::Array;

/// Magic bytes identifying a `.pdpw` file.
pub(crate) const MAGIC: [u8; 7] = *b"PDPW\0\0\0";
/// Current format version.
pub(crate) const VERSION: u8 = 1;

/// KEM algorithm identifier: X25519 + ML-KEM-768 hybrid.
pub(crate) const KEM_HYBRID_MLKEM768: u8 = 1;
/// AEAD algorithm identifier: ChaCha20-Poly1305.
pub(crate) const AEAD_CHACHA20_POLY1305: u8 = 1;
/// KDF algorithm identifier: Argon2id.
pub(crate) const KDF_ARGON2ID: u8 = 1;

/// Per-file Argon2 salt length, in bytes.
pub(crate) const SALT_LEN: usize = 32;
/// Per-encryption AEAD nonce length, in bytes.
pub(crate) const NONCE_LEN: usize = 12;
/// ML-KEM-768 ciphertext length, in bytes (FIPS 203).
pub(crate) const MLKEM_CT_LEN: usize = 1088;
/// X25519 public key length, in bytes.
pub(crate) const X25519_PK_LEN: usize = 32;

/// HKDF `info` string; domain-separates the AEAD key from other uses.
pub(crate) const HKDF_INFO: &[u8] = b"pdpw v1 aead key";

/// Length of the fixed-size part of the header, in bytes.
pub(crate) const HEADER_LEN: usize = 7 // magic
    + 1 // version
    + 1 // kem
    + 1 // aead
    + 1 // kdf
    + SALT_LEN
    + NONCE_LEN
    + MLKEM_CT_LEN
    + X25519_PK_LEN;

/// A parsed and validated `.pdpw` header.
#[derive(Debug)]
pub(crate) struct Header {
    /// The exact header bytes, authenticated as AEAD associated data.
    pub raw: Vec<u8>,
    /// Offset of the first body byte after the header.
    pub body_start: usize,
    /// Per-file Argon2 salt.
    pub salt: [u8; SALT_LEN],
    /// Per-encryption AEAD nonce.
    pub nonce: [u8; NONCE_LEN],
    /// ML-KEM-768 ciphertext.
    pub ml_kem_ct: Ciphertext<ml_kem::MlKem768>,
    /// Ephemeral X25519 public key.
    pub x25519_epk: [u8; X25519_PK_LEN],
}

/// Build a header for the given randomness and KEM output.
pub(crate) fn build(
    salt: &[u8; SALT_LEN],
    nonce: &[u8; NONCE_LEN],
    kem_ct: &[u8; MLKEM_CT_LEN],
    x25519_epk: &[u8; X25519_PK_LEN],
) -> Vec<u8> {
    let mut raw = Vec::with_capacity(HEADER_LEN);
    raw.extend_from_slice(&MAGIC);
    raw.push(VERSION);
    raw.push(KEM_HYBRID_MLKEM768);
    raw.push(AEAD_CHACHA20_POLY1305);
    raw.push(KDF_ARGON2ID);
    raw.extend_from_slice(salt);
    raw.extend_from_slice(nonce);
    raw.extend_from_slice(kem_ct);
    raw.extend_from_slice(x25519_epk);
    raw
}

/// Errors raised while parsing a header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HeaderError {
    BadMagic,
    UnsupportedVersion(u8),
    UnsupportedKem(u8),
    UnsupportedAead(u8),
    UnsupportedKdf(u8),
    Malformed,
}

/// Parse the fixed-size header, rejecting unknown versions and algorithms.
pub(crate) fn parse(bytes: &[u8]) -> Result<Header, HeaderError> {
    if bytes.len() < HEADER_LEN {
        return Err(HeaderError::Malformed);
    }
    if !bytes.starts_with(&MAGIC) {
        return Err(HeaderError::BadMagic);
    }
    let version = *bytes.get(7).ok_or(HeaderError::Malformed)?;
    if version != VERSION {
        return Err(HeaderError::UnsupportedVersion(version));
    }
    let kem = *bytes.get(8).ok_or(HeaderError::Malformed)?;
    let aead = *bytes.get(9).ok_or(HeaderError::Malformed)?;
    let kdf = *bytes.get(10).ok_or(HeaderError::Malformed)?;
    if kem != KEM_HYBRID_MLKEM768 {
        return Err(HeaderError::UnsupportedKem(kem));
    }
    if aead != AEAD_CHACHA20_POLY1305 {
        return Err(HeaderError::UnsupportedAead(aead));
    }
    if kdf != KDF_ARGON2ID {
        return Err(HeaderError::UnsupportedKdf(kdf));
    }

    let rest = bytes.get(11..HEADER_LEN).ok_or(HeaderError::Malformed)?;
    let (salt_bytes, rest) = rest.split_at(SALT_LEN);
    let (nonce_bytes, rest) = rest.split_at(NONCE_LEN);
    let (ct_bytes, rest) = rest.split_at(MLKEM_CT_LEN);
    let (epk_bytes, _) = rest.split_at(X25519_PK_LEN);

    let mut salt = [0u8; SALT_LEN];
    salt.copy_from_slice(salt_bytes);
    let mut nonce = [0u8; NONCE_LEN];
    nonce.copy_from_slice(nonce_bytes);
    let mut x25519_epk = [0u8; X25519_PK_LEN];
    x25519_epk.copy_from_slice(epk_bytes);

    let ct_array: &Array<u8, _> = ct_bytes.try_into().map_err(|_| HeaderError::Malformed)?;
    let ml_kem_ct = Ciphertext::<ml_kem::MlKem768>::from(*ct_array);

    Ok(Header {
        raw: bytes
            .get(..HEADER_LEN)
            .ok_or(HeaderError::Malformed)?
            .to_vec(),
        body_start: HEADER_LEN,
        salt,
        nonce,
        ml_kem_ct,
        x25519_epk,
    })
}
