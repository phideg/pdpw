//! Round-trip, tamper-detection, and format tests for the `.pdpw` encryption.

use super::*;

const PASS: &str = "correct horse battery staple";

#[test]
fn round_trip() {
    let plaintext = b"user: alice\npassword: hunter2\n";
    let sealed = seal(plaintext, PASS).expect("seal should succeed");
    let opened = open(&sealed.bytes, PASS).expect("open should succeed");
    assert_eq!(opened.plaintext, plaintext);
}

#[test]
fn empty_plaintext_round_trips() {
    let sealed = seal(b"", PASS).expect("seal should succeed");
    let opened = open(&sealed.bytes, PASS).expect("open should succeed");
    assert_eq!(opened.plaintext, Vec::<u8>::new());
}

#[test]
fn same_plaintext_produces_different_files() {
    let a = seal(b"same", PASS).expect("seal a");
    let b = seal(b"same", PASS).expect("seal b");
    assert_ne!(a.bytes, b.bytes, "fresh salt/nonce/ephemeral key per seal");
    // Both must still open.
    assert_eq!(open(&a.bytes, PASS).expect("open a").plaintext, b"same");
    assert_eq!(open(&b.bytes, PASS).expect("open b").plaintext, b"same");
}

#[test]
fn wrong_passphrase_is_generic_decryption_error() {
    let sealed = seal(b"secret", PASS).expect("seal");
    assert_eq!(
        open(&sealed.bytes, "wrong passphrase").unwrap_err(),
        EncryptionError::Decryption
    );
}

#[test]
fn tampering_any_ciphertext_byte_fails() {
    let mut sealed = seal(b"secret payload", PASS).expect("seal");
    let body_start = header::HEADER_LEN + 4;
    for i in body_start..sealed.bytes.len() {
        let mut tampered = sealed.bytes.clone();
        tampered[i] ^= 0x01;
        assert_eq!(
            open(&tampered, PASS).unwrap_err(),
            EncryptionError::Decryption,
            "byte {i} must be authenticated"
        );
    }
    sealed.bytes.clear();
}

#[test]
fn tampering_any_header_byte_fails() {
    let sealed = seal(b"secret payload", PASS).expect("seal");
    for i in 0..header::HEADER_LEN {
        let mut tampered = sealed.bytes.clone();
        tampered[i] ^= 0x01;
        let result = open(&tampered, PASS);
        assert!(
            result.is_err(),
            "header byte {i} must be authenticated (got {result:?})"
        );
    }
}

#[test]
fn bad_magic_is_rejected() {
    let mut sealed = seal(b"secret", PASS).expect("seal");
    sealed.bytes[0] = b'X';
    assert!(matches!(
        open(&sealed.bytes, PASS),
        Err(EncryptionError::BadMagic)
    ));
}

#[test]
fn unknown_version_is_rejected() {
    let mut sealed = seal(b"secret", PASS).expect("seal");
    sealed.bytes[7] = 99;
    assert_eq!(
        open(&sealed.bytes, PASS).unwrap_err(),
        EncryptionError::UnsupportedVersion(99)
    );
}

#[test]
fn unknown_algorithms_are_rejected() {
    let sealed = seal(b"secret", PASS).expect("seal");
    let mut bad = sealed.bytes.clone();
    bad[8] = 99;
    assert_eq!(
        open(&bad, PASS).unwrap_err(),
        EncryptionError::UnsupportedKem(99)
    );
    let mut bad = sealed.bytes.clone();
    bad[9] = 99;
    assert_eq!(
        open(&bad, PASS).unwrap_err(),
        EncryptionError::UnsupportedAead(99)
    );
    let mut bad = sealed.bytes.clone();
    bad[10] = 99;
    assert_eq!(
        open(&bad, PASS).unwrap_err(),
        EncryptionError::UnsupportedKdf(99)
    );
}

#[test]
fn truncated_file_is_rejected() {
    let sealed = seal(b"secret", PASS).expect("seal");
    for len in 0..sealed.bytes.len() {
        assert!(
            open(&sealed.bytes[..len], PASS).is_err(),
            "truncation at {len} must fail"
        );
    }
}

#[test]
fn trailing_bytes_are_rejected() {
    // The ciphertext length field must account for the whole file; appended
    // bytes make the file malformed.
    let sealed = seal(b"secret", PASS).expect("seal");
    let mut extended = sealed.bytes.clone();
    extended.push(0);
    assert_eq!(
        open(&extended, PASS).unwrap_err(),
        EncryptionError::Malformed
    );
}

#[test]
fn key_debug_is_redacted() {
    let key = Key::from_bytes([7u8; 32]);
    let rendered = format!("{key:?}");
    assert_eq!(rendered, "Key(<redacted>)");
    assert!(!rendered.contains("7, 7, 7"));
}

#[test]
fn legacy_age_file_opens() {
    let bytes = include_bytes!("../../tests/legacy_age.pdpw");
    let opened = open(bytes, PASS).expect("open legacy file");
    assert_eq!(opened.plaintext, b"user: alice\npassword: hunter2\n");
}

#[test]
fn legacy_age_file_rejects_wrong_passphrase() {
    let bytes = include_bytes!("../../tests/legacy_age.pdpw");
    assert_eq!(
        open(bytes, "wrong").unwrap_err(),
        EncryptionError::Decryption
    );
}

#[test]
fn opened_file_debug_is_redacted() {
    let opened = OpenedFile {
        plaintext: b"sensitive plaintext".to_vec(),
    };
    let rendered = format!("{opened:?}");
    assert_eq!(rendered, "OpenedFile { plaintext: \"<redacted>\" }");
    assert!(!rendered.contains("sensitive plaintext"));
    assert!(!format!("{opened:#?}").contains("sensitive plaintext"));
}

#[test]
fn legacy_age_file_rejects_truncated_body() {
    let bytes = include_bytes!("../../tests/legacy_age.pdpw");
    assert_eq!(
        open(&bytes[..bytes.len() - 1], PASS).unwrap_err(),
        EncryptionError::Decryption
    );
}

#[test]
fn guarded_argon2_memory_preserves_kdf_output() {
    let salt = [42u8; SALT_LEN];
    let derived = passphrase_key(PASS, &salt).expect("guarded KDF");
    let (m_cost, t_cost, p_cost) = ARGON2_PARAMS;
    let params = Params::new(m_cost, t_cost, p_cost, Some(32)).expect("params");
    let argon = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
    let mut expected = Zeroizing::new([0u8; 32]);
    argon
        .hash_password_into(PASS.as_bytes(), &salt, &mut *expected)
        .expect("reference KDF");
    assert_eq!(*derived, *expected);
}
