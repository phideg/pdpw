//! Reading the previous `.pdpw` format, which was an `age` file encrypted to a
//! passphrase (the scrypt recipient).
//!
//! Only decryption is supported; the next save writes the current format.

use std::iter;

use age::secrecy::SecretString;
use zeroize::Zeroizing;

/// Whether `bytes` looks like a legacy `age` file.
pub(crate) fn is_age(bytes: &[u8]) -> bool {
    bytes.starts_with(b"age-encryption.org/v1")
}

/// Decrypt a legacy `age` file with `passphrase`.
///
/// Returns `None` if the file is not a passphrase-encrypted age file or the
/// passphrase is wrong.
pub(crate) fn decrypt(bytes: &[u8], passphrase: &str) -> Option<Vec<u8>> {
    let decryptor = age::Decryptor::new_buffered(bytes).ok()?;
    if !decryptor.is_scrypt() {
        return None;
    }
    let identity = age::scrypt::Identity::new(SecretString::from(passphrase.to_owned()));
    let mut reader = decryptor
        .decrypt(iter::once(&identity as &dyn age::Identity))
        .ok()?;
    let mut plaintext = Zeroizing::new(Vec::new());
    std::io::Read::read_to_end(&mut reader, &mut plaintext).ok()?;
    Some(std::mem::take(&mut *plaintext))
}
