//! The Cloudflare API token with which the certificate's keeper (`https.rs`)
//! writes its DNS-01 records: never in the site file and never logged. It
//! needs `Zone > DNS > Edit` on the zone of `https_domain` only.
//!
//! It is the systemd credential [`CREDENTIAL`], sealed on the box and
//! decrypted by systemd into `$CREDENTIALS_DIRECTORY` at each start, so a new
//! token needs a restart of the server. The server only reads it:
//! `set-token` refuses and names it.

/// The systemd credential that holds the token, also its file name
/// under `/etc/credstore.encrypted`: the server's unit imports it
/// (`ImportCredential=`, which unlike `LoadCredentialEncrypted=` leaves the
/// unit running when the file does not exist).
pub const CREDENTIAL: &str = "iemmixer-cloudflare";

/// Why `set-token` refuses.
pub const SET_TOKEN_REFUSED: &str = "set-token stores nothing: the token is the systemd credential `iemmixer-cloudflare` (`systemd-creds encrypt --name=iemmixer-cloudflare --with-key=auto - /etc/credstore.encrypted/iemmixer-cloudflare`, then restart the server)";

/// What the status says while there is no token.
pub const NO_TOKEN: &str = "no Cloudflare API token: `iem-server cloudflare set-token` says how to set it \
     (a token with Zone > DNS > Edit on the name's zone)";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_token_refused_names_the_credential() {
        assert!(SET_TOKEN_REFUSED.contains(CREDENTIAL));
    }
}
