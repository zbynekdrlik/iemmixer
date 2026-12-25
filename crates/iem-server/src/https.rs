//! The certificates of the HTTPS listener (#189).
//!
//! With the site's `[acme]`, wstack's keeper gets `https_domain`'s
//! certificate from Let's Encrypt and renews it; a new one needs no restart.
//! What it keeps is in `secrets/https/` next to the site file, the folder the
//! service may write. Before the keeper has one, and always without `[acme]`,
//! the listener shows the site's own `tls_cert`/`tls_key`.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::{Arc, PoisonError};

use axum_server::tls_rustls::RustlsConfig;
use iem_core::Config;
use iem_core::config::{AcmeConfig, LETS_ENCRYPT};
use iem_core::tunnel::CertStatus;
use rustls::pki_types::pem::PemObject as _;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::server::{ClientHello, ResolvesServerCert};
use rustls::sign::CertifiedKey;
use wstack_https::{Certificate, Https, Kept, Store};

use crate::CertStatusCell;
use crate::cf_token::{CREDENTIAL, NO_TOKEN};
use crate::secrets::SECRETS_DIR;

/// What the listener shows: the kept certificate, and while there is none,
/// the other one.
#[derive(Debug)]
struct Certificates {
    kept: Option<Kept>,
    other: Option<Arc<CertifiedKey>>,
}

impl ResolvesServerCert for Certificates {
    fn resolve(&self, hello: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        let kept = self.kept.as_ref().and_then(|kept| kept.resolve(hello));
        kept.or_else(|| self.other.clone())
    }
}

/// The site's own certificate files.
struct Files {
    cert: PathBuf,
    key: PathBuf,
}

impl Files {
    /// The chain and its key; `None` when one of them is missing.
    fn read(&self) -> Result<Option<(String, String)>, String> {
        let read = |path: &Path| match std::fs::read(path) {
            // Around the certificates there may be text in any encoding.
            Ok(text) => Ok(Some(String::from_utf8_lossy(&text).into_owned())),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("{}: {e}", path.display())),
        };
        Ok(read(&self.cert)?.zip(read(&self.key)?))
    }

    /// As the listener shows them, whatever name they are for.
    fn load(&self) -> Result<Option<Arc<CertifiedKey>>, String> {
        let both = self.read()?;
        both.map(|(chain, key)| certified(&chain, &key)).transpose()
    }
}

fn certified(chain: &str, key: &str) -> Result<Arc<CertifiedKey>, String> {
    let chain = CertificateDer::pem_slice_iter(chain.as_bytes())
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("the certificate does not parse: {e}"))?;
    let key = PrivateKeyDer::from_pem_slice(key.as_bytes())
        .map_err(|e| format!("the private key does not parse: {e}"))?;
    CertifiedKey::from_der(chain, key, &rustls::crypto::ring::default_provider())
        .map(Arc::new)
        .map_err(|e| format!("the certificate and the key do not go together: {e}"))
}

/// A self-signed certificate for `name`, made in memory: no browser trusts
/// it, but whoever insists gets in while the keeper has none yet.
fn stand_in(name: &str) -> Result<Arc<CertifiedKey>, String> {
    let made = rcgen::generate_simple_self_signed([name.to_string()]).map_err(|e| e.to_string())?;
    certified(&made.cert.pem(), &made.signing_key.serialize_pem())
}

/// How the HTTPS listener of the site in `config_dir` is set up, or `None`
/// when there is nothing to show and no keeper to get it. `credentials` is
/// systemd's folder (`$CREDENTIALS_DIRECTORY`). The keeper ends when
/// the last clone of what is returned goes; how it stands goes to `status`.
pub fn listener(
    config: &Config,
    config_dir: &Path,
    credentials: Option<&Path>,
    status: &CertStatusCell,
) -> Option<RustlsConfig> {
    let files = Files {
        cert: config_dir.join(&config.tls_cert),
        key: config_dir.join(&config.tls_key),
    };
    let loaded = files.load().unwrap_or_else(|e| {
        tracing::error!("Failed to load TLS certificates: {e}");
        None
    });
    let certificates = match (&config.acme, &config.https_domain) {
        (Some(acme), Some(name)) => Certificates {
            other: loaded.or_else(|| {
                stand_in(name)
                    .inspect_err(|e| tracing::error!("no stand-in certificate: {e}"))
                    .ok()
            }),
            kept: keep(name, acme, &files, store(config_dir, credentials), status),
        },
        _ => {
            if loaded.is_none() {
                tracing::warn!("TLS enabled but no usable certificate at {:?}", files.cert);
            }
            Certificates {
                kept: None,
                other: Some(loaded?),
            }
        }
    };
    match wstack_https::config(Arc::new(certificates)) {
        Ok(config) => Some(RustlsConfig::from_config(Arc::new(config))),
        Err(e) => {
            tracing::error!("HTTPS cannot be set up: {e}");
            None
        }
    }
}

/// Where the keeper's things are; the token is systemd's credential.
fn store(config_dir: &Path, credentials: Option<&Path>) -> Store {
    let store = Store::new(&config_dir.join(SECRETS_DIR).join("https"));
    match credentials {
        Some(folder) => store.token_in(&folder.join(CREDENTIAL)),
        None => store,
    }
}

/// Starts the keeper of `name`. `None` when the site names another authority
/// than Let's Encrypt, the only one wstack asks.
fn keep(
    name: &str,
    acme: &AcmeConfig,
    files: &Files,
    store: Store,
    status: &CertStatusCell,
) -> Option<Kept> {
    let tell = {
        let status = Arc::clone(status);
        move |https: Https| {
            *status.write().unwrap_or_else(PoisonError::into_inner) = Some(CertStatus {
                expires: https.until.and_then(|until| until.try_into().ok()),
                last_error: https.error,
            });
        }
    };
    if acme.directory != LETS_ENCRYPT {
        let why = format!("[acme] directory: certificates come only from {LETS_ENCRYPT}");
        tracing::error!("nobody keeps the certificate: {why}");
        tell(Https {
            error: Some(why),
            ..Https::default()
        });
        return None;
    }
    if *acme != AcmeConfig::default() {
        tracing::warn!("[acme] contact and propagation_s have no effect any more");
    }
    carry_over(&store, name, files);
    Some(wstack_https::keep(
        name.into(),
        "iemmixer",
        NO_TOKEN.into(),
        store,
        tell,
    ))
}

/// Puts the certificate that the versions before wstack kept in the site's files
/// into the store when that has none, so that no new one is asked for. The
/// files stay as they are: the version before needs them when a deploy goes
/// back.
fn carry_over(store: &Store, name: &str, files: &Files) {
    // One that cannot be used is the keeper's to tell and to replace.
    if !matches!(store.certificate(name), Ok(None)) {
        return;
    }
    let carried = files.read().and_then(|both| {
        let Some((chain, key)) = both else {
            return Ok(false);
        };
        let present = Certificate::read(format!("{chain}\n{key}"), name)?;
        store.keep_certificate(&present)?;
        Ok(true)
    });
    match carried {
        Ok(true) => tracing::info!(name, "the certificate of the site's files is carried over"),
        Ok(false) => {}
        Err(e) => {
            tracing::warn!(
                name,
                "the certificate of the site's files is not carried over: {e}"
            );
        }
    }
}

#[cfg(test)]
mod tests;
