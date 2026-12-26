//! The JSON Web Token (RFC 7519) of Web Push: the VAPID token (RFC 8292),
//! ES256 with the VAPID key.
//!
//! In place of jsonwebtoken 11.1 (`rust_crypto`), whose p256/p384 0.13 held
//! crypto-bigint 0.5 (RUSTSEC-2026-0387, #74). The token is the one
//! jsonwebtoken wrote, byte for byte: the header [`ES256_HEADER`], the
//! claims as serde_json writes them, each base64url without padding, then
//! the deterministic (RFC 6979) P-256 signature over `<header>.<claims>` as
//! `r || s`, 64 bytes (RFC 7518 §3.4). A login is no JWT (`wstack-login`).

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use p256::ecdsa::{Signature, SigningKey, signature::Signer};
use serde::Serialize;

/// The header of the VAPID token, as jsonwebtoken's `Header::new(ES256)`
/// wrote it.
pub const ES256_HEADER: &str = r#"{"typ":"JWT","alg":"ES256"}"#;

/// The claims could not be written, or the key could not sign. Never holds
/// a part of the token.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the token could not be made")]
pub struct JwtError;

/// An ES256 token of `claims`, signed with `key`.
pub fn encode_es256<T: Serialize + ?Sized>(
    claims: &T,
    key: &p256::SecretKey,
) -> Result<String, JwtError> {
    let claims = serde_json::to_vec(claims).map_err(|_| JwtError)?;
    let input = format!("{}.{}", B64.encode(ES256_HEADER), B64.encode(claims));
    let signature: Signature = SigningKey::from(key)
        .try_sign(input.as_bytes())
        .map_err(|_| JwtError)?;
    Ok(format!("{input}.{}", B64.encode(signature.to_bytes())))
}

#[cfg(test)]
mod tests;
