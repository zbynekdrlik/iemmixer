//! The token jsonwebtoken wrote, pinned by a known answer computed outside
//! this crate (a pure-Python RFC 6979 that reproduces RFC 6979 A.2.5,
//! checked again with OpenSSL). Values are synthetic (P6). No part of a
//! token is one string literal here: the parts are joined at run time.

use super::*;
use p256::ecdsa::{VerifyingKey, signature::Verifier};
use serde_json::Value;

/// The VAPID claims as `push::build_vapid_header` writes them: a
/// `serde_json::Value` whose keys are already in sorted order, so its
/// bytes are the same whether serde_json keeps insertion order or not.
fn vapid_claims() -> Value {
    serde_json::json!({
        "aud": "https://push.example.org",
        "exp": 2_000_000_000u64,
        "sub": "mailto:ops@example.org",
    })
}

fn key() -> p256::SecretKey {
    p256::SecretKey::from_slice(&[7u8; 32]).unwrap()
}

/// The parts of `encode_es256(&vapid_claims(), &key())`: the RFC 6979
/// P-256/SHA-256 signature of the signing input with the scalar 0x07…07,
/// computed in Python and verified with OpenSSL.
const KAT_HEADER: &str = "eyJ0eXAiOiJKV1QiLCJhbGciOiJFUzI1NiJ9";
const KAT_CLAIMS: &str = "eyJhdWQiOiJodHRwczovL3B1c2guZXhhbXBsZS5vcmciLCJleHAiOjIwMDAwMDAwMDAsInN1YiI6Im1haWx0bzpvcHNAZXhhbXBsZS5vcmcifQ";
const KAT_SIGNATURE: &str =
    "mkGpFV-Ce-nrADyvP9PFB7NBDArtKzjZ5goJRdWICMPgr1wP1_Jm96jWCUkS42Ww7i5wyj9xVXkY4lV2rmVI4A";

#[test]
fn an_es256_token_is_the_rfc_6979_signature_as_r_and_s() {
    let token = encode_es256(&vapid_claims(), &key()).unwrap();
    assert_eq!(token, format!("{KAT_HEADER}.{KAT_CLAIMS}.{KAT_SIGNATURE}"));
    assert_eq!(B64.decode(KAT_HEADER).unwrap(), ES256_HEADER.as_bytes());
    let header: Value = serde_json::from_str(ES256_HEADER).unwrap();
    assert_eq!(
        (header["typ"].as_str(), header["alg"].as_str()),
        (Some("JWT"), Some("ES256"))
    );
}

#[test]
fn an_es256_signature_verifies_with_the_public_key_only() {
    let token = encode_es256(&vapid_claims(), &key()).unwrap();
    let (input, signature) = token.rsplit_once('.').unwrap();
    let bytes = B64.decode(signature).unwrap();
    assert_eq!(bytes.len(), 64, "r || s");
    let signature = Signature::from_slice(&bytes).unwrap();
    let verifying = VerifyingKey::from(&SigningKey::from(&key()));
    assert!(verifying.verify(input.as_bytes(), &signature).is_ok());
    let other = p256::SecretKey::from_slice(&[8u8; 32]).unwrap();
    let other = VerifyingKey::from(&SigningKey::from(&other));
    assert!(other.verify(input.as_bytes(), &signature).is_err());
    let changed = input.replacen(KAT_CLAIMS, &B64.encode("{}"), 1);
    assert!(verifying.verify(changed.as_bytes(), &signature).is_err());
    let claims: Value = serde_json::from_slice(&B64.decode(KAT_CLAIMS).unwrap()).unwrap();
    assert_eq!(claims, vapid_claims());
}

#[test]
fn claims_that_serde_json_cannot_write_are_an_error_that_shows_nothing() {
    // A map with non-string keys is no JSON object.
    let claims: std::collections::BTreeMap<(u8, u8), u8> = [((1, 2), 3)].into();
    let error = encode_es256(&claims, &key()).unwrap_err();
    assert_eq!(error.to_string(), "the token could not be made");
}
