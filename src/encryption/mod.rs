//! Hybrid post-quantum encryption for `.pdpw` files.
//!
//! # Construction
//!
//! A `.pdpw` file is a plaintext header followed by an AEAD ciphertext:
//!
//! ```text
//! magic (7)          = "PDPW\0\0\0"
//! version (u8)       = 1
//! kem (u8)           = 1 (X25519 + ML-KEM-768, hybrid)
//! aead (u8)          = 1 (ChaCha20-Poly1305)
//! kdf (u8)           = 1 (Argon2id)
//! salt (32)          random, per file
//! nonce (12)         random, per encryption
//! ml_kem_ct (1088)   ML-KEM-768 encapsulation of a random shared secret
//! x25519_epk (32)    ephemeral X25519 public key
//! ct_len (u32 LE)    length of the ciphertext (u32 little-endian)
//! ciphertext         ChaCha20-Poly1305 ciphertext + 16-byte tag
//! ```
//!
//! # Key schedule
//!
//! 1. `kek` = Argon2id(passphrase, salt, 64 MiB, t=3, p=1) — 32 bytes.
//! 2. ML-KEM-768: the 64-byte decapsulation seed is `kek || kek`; the
//!    encapsulation key is derived from it and encapsulates to `ss_kem`.
//! 3. X25519: the recipient static secret is `kek`; a fresh ephemeral key
//!    pair is generated per encryption and yields `ss_x`.
//! 4. `ikm` = `kek || ss_kem || ss_x`; `aead_key` = HKDF-SHA256(ikm, salt,
//!    info = "pdpw v1 aead key") — 32 bytes.
//!
//! The KEM keys are derived from the passphrase, so the passphrase is the only
//! secret: there is no key pair stored anywhere. A wrong passphrase produces a
//! different `kek`, hence different `ss_kem` and `ss_x`, hence a failed AEAD
//! tag. The header is authenticated as AEAD associated data, so every header
//! field is authenticated too.
//!
//! # Threat model
//!
//! An attacker who does not know the passphrase cannot decrypt the file,
//! including an adversary with a quantum computer: recovering `kek` requires
//! breaking both ML-KEM-768 (post-quantum) and X25519 (classical), and
//! inverting the Argon2id stretching. The passphrase is the only secret;
//! anyone who knows it can decrypt. There is no protection against a
//! compromised endpoint (keylogger, memory scraper) or against metadata (file
//! size, mtime).

mod age_file;
mod header;

use argon2::{Algorithm, Argon2, Params, Version};
use chacha20poly1305::{
    ChaCha20Poly1305, KeyInit,
    aead::{Aead, Key as AeadKey, Nonce, Payload},
};
use hkdf::Hkdf;
use ml_kem::Seed;
use ml_kem::kem::{Decapsulate as _, Encapsulate as _};
use sha2::Sha256;
use x25519_dalek::{PublicKey, StaticSecret};
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

use crate::encryption::header::{HKDF_INFO, MLKEM_CT_LEN, NONCE_LEN, SALT_LEN};

/// Argon2id parameters (memory in KiB, iterations, parallelism).
///
/// Production uses 64 MiB, t=3, p=1. Unit tests use a deliberately tiny
/// parameter set: they exercise the format and the crypto wiring, not the
/// cost of the KDF, and the real cost makes a debug-build test suite take
/// minutes.
#[cfg(not(test))]
const ARGON2_PARAMS: (u32, u32, u32) = (64 * 1024, 3, 1);
#[cfg(test)]
const ARGON2_PARAMS: (u32, u32, u32) = (8, 1, 1);

/// Errors from key derivation, sealing, or opening a `.pdpw` file.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum EncryptionError {
    /// The file does not start with the `.pdpw` magic bytes.
    #[error("not a .pdpw file")]
    BadMagic,
    /// The file uses a format version this build does not understand.
    #[error("unsupported .pdpw version {0}")]
    UnsupportedVersion(u8),
    /// The file uses a KEM this build does not understand.
    #[error("unsupported KEM algorithm {0}")]
    UnsupportedKem(u8),
    /// The file uses an AEAD this build does not understand.
    #[error("unsupported AEAD algorithm {0}")]
    UnsupportedAead(u8),
    /// The file uses a KDF this build does not understand.
    #[error("unsupported KDF algorithm {0}")]
    UnsupportedKdf(u8),
    /// The file is malformed or truncated.
    #[error("malformed .pdpw file")]
    Malformed,
    /// The passphrase was wrong, or the file was tampered with.
    ///
    /// This is deliberately the only decryption failure: it must not be
    /// possible to tell a wrong passphrase from tampering.
    #[error("failed to decrypt: wrong passphrase or corrupted file")]
    Decryption,
    /// The operating system's random number generator failed.
    #[error("system random number generator failed")]
    Random,
    /// An Argon2 parameter set could not be constructed.
    #[error("invalid key derivation parameters")]
    KdfParameters,
}

impl From<header::HeaderError> for EncryptionError {
    fn from(err: header::HeaderError) -> Self {
        match err {
            header::HeaderError::BadMagic => Self::BadMagic,
            header::HeaderError::UnsupportedVersion(v) => Self::UnsupportedVersion(v),
            header::HeaderError::UnsupportedKem(v) => Self::UnsupportedKem(v),
            header::HeaderError::UnsupportedAead(v) => Self::UnsupportedAead(v),
            header::HeaderError::UnsupportedKdf(v) => Self::UnsupportedKdf(v),
            header::HeaderError::Malformed => Self::Malformed,
        }
    }
}

/// A 32-byte symmetric key. `Debug` is redacted; the bytes are zeroized on drop.
#[derive(Clone, Zeroize, ZeroizeOnDrop)]
pub struct Key([u8; 32]);

impl Key {
    /// Build a key from raw bytes.
    #[must_use]
    pub const fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    /// Borrow the key bytes.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

impl std::fmt::Debug for Key {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Key(<redacted>)")
    }
}

/// A `.pdpw` file that has been decrypted and authenticated.
pub struct OpenedFile {
    /// The plaintext contents of the file.
    pub plaintext: Vec<u8>,
}

impl std::fmt::Debug for OpenedFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OpenedFile")
            .field("plaintext", &"<redacted>")
            .finish()
    }
}

/// Result of encrypting a plaintext: the complete `.pdpw` file bytes.
#[derive(Debug)]
pub struct Sealed {
    /// The complete file contents.
    pub bytes: Vec<u8>,
}

/// Encrypt `plaintext` under `passphrase`, returning the complete file bytes.
///
/// A fresh random salt, nonce, ephemeral X25519 key, and ML-KEM encapsulation
/// are generated on every call; encrypting the same plaintext twice with the
/// same passphrase produces different bytes.
pub fn seal(plaintext: &[u8], passphrase: &str) -> Result<Sealed, EncryptionError> {
    let mut salt = [0u8; SALT_LEN];
    let mut nonce = [0u8; NONCE_LEN];
    random_bytes(&mut salt)?;
    random_bytes(&mut nonce)?;

    let kek = passphrase_key(passphrase, &salt)?;

    // ML-KEM-768: the decapsulation seed is the stretched passphrase twice.
    let dk = decapsulation_key(&kek);
    let ek = dk.encapsulation_key().clone();
    let (kem_ct, kem_ss) = ek.encapsulate();
    let kem_ss = Zeroizing::new(kem_ss);
    let kem_ct_bytes: [u8; MLKEM_CT_LEN] = kem_ct
        .as_slice()
        .try_into()
        .map_err(|_| EncryptionError::Malformed)?;

    // X25519: the recipient static secret is the stretched passphrase; the
    // ephemeral public half travels in the header.
    let stat = StaticSecret::from(*kek);
    let ephemeral = x25519_dalek::EphemeralSecret::random();
    let x_epk = PublicKey::from(&ephemeral).to_bytes();
    let x_ss = ephemeral.diffie_hellman(&PublicKey::from(&stat));
    let x_ss_bytes = Zeroizing::new(x_ss.to_bytes());

    let mut aead_key = Zeroizing::new(derive_aead_key(&kek, kem_ss.as_slice(), &x_ss_bytes, &salt));
    let header = header::build(&salt, &nonce, &kem_ct_bytes, &x_epk);

    let aead_key_ref: &AeadKey<ChaCha20Poly1305> = (&*aead_key).into();
    let cipher = ChaCha20Poly1305::new(aead_key_ref);
    let nonce_ref: &Nonce<ChaCha20Poly1305> = (&nonce).into();
    let ciphertext = cipher
        .encrypt(
            nonce_ref,
            Payload {
                msg: plaintext,
                aad: &header,
            },
        )
        .map_err(|_| EncryptionError::Decryption)?;
    aead_key.zeroize();
    drop(kek);

    let mut bytes = header;
    let ct_len = u32::try_from(ciphertext.len()).map_err(|_| EncryptionError::Malformed)?;
    bytes.extend_from_slice(&ct_len.to_le_bytes());
    bytes.extend_from_slice(&ciphertext);
    Ok(Sealed { bytes })
}

/// Decrypt a `.pdpw` file with `passphrase`.
///
/// Both the current format and the legacy `age` passphrase format are
/// accepted; the format is detected from the file contents. The header is
/// parsed and validated first; unknown versions and algorithms are rejected
/// with a specific error. Any decryption failure after that is reported as
/// [`EncryptionError::Decryption`].
pub fn open(ciphertext: &[u8], passphrase: &str) -> Result<OpenedFile, EncryptionError> {
    if age_file::is_age(ciphertext) {
        let plaintext =
            age_file::decrypt(ciphertext, passphrase).ok_or(EncryptionError::Decryption)?;
        return Ok(OpenedFile { plaintext });
    }
    let header = header::parse(ciphertext)?;
    let len_end = header.body_start + 4;
    let ct_len = u32::from_le_bytes(
        ciphertext
            .get(header.body_start..len_end)
            .ok_or(EncryptionError::Malformed)?
            .try_into()
            .map_err(|_| EncryptionError::Malformed)?,
    ) as usize;
    let ct_end = len_end
        .checked_add(ct_len)
        .ok_or(EncryptionError::Malformed)?;
    if ct_end != ciphertext.len() {
        return Err(EncryptionError::Malformed);
    }
    let ct = ciphertext
        .get(len_end..ct_end)
        .ok_or(EncryptionError::Malformed)?;

    let kek = passphrase_key(passphrase, &header.salt)?;

    let dk = decapsulation_key(&kek);
    let kem_ss = dk.decapsulate(&header.ml_kem_ct);
    let kem_ss = Zeroizing::new(kem_ss);

    let stat = StaticSecret::from(*kek);
    let x_ss = stat.diffie_hellman(&PublicKey::from(header.x25519_epk));
    if !x_ss.was_contributory() {
        return Err(EncryptionError::Decryption);
    }
    let x_ss_bytes = Zeroizing::new(x_ss.to_bytes());

    let aead_key = Zeroizing::new(derive_aead_key(
        &kek,
        kem_ss.as_slice(),
        &x_ss_bytes,
        &header.salt,
    ));
    let aead_key_ref: &AeadKey<ChaCha20Poly1305> = (&*aead_key).into();
    let cipher = ChaCha20Poly1305::new(aead_key_ref);
    let nonce_ref: &Nonce<ChaCha20Poly1305> = (&header.nonce).into();
    let plaintext = cipher
        .decrypt(
            nonce_ref,
            Payload {
                msg: ct,
                aad: &header.raw,
            },
        )
        .map_err(|_| EncryptionError::Decryption)?;

    Ok(OpenedFile { plaintext })
}

/// Argon2id(passphrase, salt) — the stretched passphrase key.
fn passphrase_key(passphrase: &str, salt: &[u8]) -> Result<Zeroizing<[u8; 32]>, EncryptionError> {
    let (m_cost, t_cost, p_cost) = ARGON2_PARAMS;
    let params = Params::new(m_cost, t_cost, p_cost, Some(32))
        .map_err(|_| EncryptionError::KdfParameters)?;
    // The crate-owned allocation is not wiped on drop, even with `zeroize`.
    // Supply our own guarded working memory so errors and unwinding wipe it too.
    let mut blocks = Zeroizing::new(Vec::new());
    blocks
        .try_reserve_exact(params.block_count())
        .map_err(|_| EncryptionError::KdfParameters)?;
    blocks.resize(params.block_count(), argon2::Block::default());
    let argon = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
    let mut out = Zeroizing::new([0u8; 32]);
    argon
        .hash_password_into_with_memory(passphrase.as_bytes(), salt, &mut *out, &mut *blocks)
        .map_err(|_| EncryptionError::KdfParameters)?;
    Ok(out)
}

/// The ML-KEM-768 decapsulation key for a stretched passphrase.
///
/// The 64-byte seed is `kek || kek`: ML-KEM derives the `d` and `z` halves of
/// its key generation seed from it. `z` is the implicit-rejection secret, so
/// the two halves being equal costs nothing (they are different inputs to the
/// hash in FIPS 203's `K-PKE` and `ML-KEM` key generation).
fn decapsulation_key(kek: &[u8; 32]) -> ml_kem::ml_kem_768::DecapsulationKey {
    let mut seed = Zeroizing::new(Seed::default());
    seed[..32].copy_from_slice(kek);
    seed[32..].copy_from_slice(kek);
    ml_kem::ml_kem_768::DecapsulationKey::new(&seed)
}

/// HKDF-SHA256 over the passphrase key and both KEM shared secrets.
fn derive_aead_key(kek: &[u8; 32], kem_ss: &[u8], x_ss: &[u8; 32], salt: &[u8]) -> [u8; 32] {
    let mut ikm = Zeroizing::new(Vec::with_capacity(32 + kem_ss.len() + 32));
    ikm.extend_from_slice(kek);
    ikm.extend_from_slice(kem_ss);
    ikm.extend_from_slice(x_ss);
    let hk = Hkdf::<Sha256>::new(Some(salt), &ikm);
    let mut okm = [0u8; 32];
    hk.expand(HKDF_INFO, &mut okm)
        .expect("32 bytes is a valid HKDF-SHA256 output length");
    okm
}

/// Fill `out` with OS RNG bytes.
fn random_bytes(out: &mut [u8]) -> Result<(), EncryptionError> {
    getrandom::fill(out).map_err(|_| EncryptionError::Random)
}

#[cfg(test)]
mod tests;
