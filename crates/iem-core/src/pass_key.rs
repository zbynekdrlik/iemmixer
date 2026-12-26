//! The key of the passes with which the box's own checks look at its live
//! server (`wstack_login::pass`, #189): the live gate, the reboot gate and
//! the soak client let themselves in with one instead of a PIN. The server
//! and `iem-soakclient` derive it alike from the text of the server's
//! `jwt_secret` file, so no other secret has to reach the box.

use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;

/// The name of the browser's cookie, which holds a login or a pass (over
/// HTTPS `__Host-` stands before it).
pub const COOKIE: &str = "iemmixer";

/// What the key is for: nothing else that is signed with the secret can be
/// taken for it.
const WHAT: &[u8] = b"iemmixer key of wstack-login's passes, 1";

/// The key derived from `secret`. `None` for an empty one: a path that never
/// loaded the secret (a default config's) takes no pass, instead of one that
/// anybody could make.
pub fn pass_key(secret: &str) -> Option<[u8; 32]> {
    if secret.is_empty() {
        return None;
    }
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).ok()?;
    mac.update(WHAT);
    Some(mac.finalize().into_bytes().into())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Computed with Python's `hmac`: another key would refuse the passes of
    /// a soak client of another version.
    #[test]
    fn the_key_is_an_hmac_of_its_purpose() {
        let hex: String = pass_key("synthetic-secret")
            .unwrap()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        assert_eq!(
            hex,
            "10b6b7120cf5003b76f85446b8be0ef5af05e9a46f6f90f9e67a02312eeb4493"
        );
    }

    #[test]
    fn another_secret_is_another_key_and_none_is_none() {
        assert_ne!(pass_key("a"), pass_key("b"));
        assert_eq!(pass_key(""), None);
    }
}
