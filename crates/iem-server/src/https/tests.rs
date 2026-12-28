//! Nobody outside is asked here: where a certificate is due, there is no
//! token that could be used, and the keeper stops at that.

use super::*;
use std::net::SocketAddr;
use std::time::Duration;

const NAME: &str = "mixer.example.org";
const DAY: i64 = 24 * 60 * 60;

/// A certificate that vouches for itself, and its key.
struct Made {
    chain: String,
    key: String,
    until: i64,
}

fn made(name: &str, days: i64) -> Made {
    let until = iem_core::unix_now() + days * DAY;
    let mut params = rcgen::CertificateParams::new([name.to_string()]).unwrap();
    let at = |second| time::OffsetDateTime::from_unix_timestamp(second).unwrap();
    // Of 90 days, as Let's Encrypt gives them: the last third is due.
    params.not_before = at(until - 90 * DAY);
    params.not_after = at(until);
    let key = rcgen::KeyPair::generate().unwrap();
    Made {
        chain: params.self_signed(&key).unwrap().pem(),
        key: key.serialize_pem(),
        until,
    }
}

struct Site {
    dir: tempfile::TempDir,
    config: Config,
    status: CertStatusCell,
}

impl Site {
    fn new(acme: Option<AcmeConfig>) -> Site {
        Site {
            dir: tempfile::tempdir().unwrap(),
            config: Config {
                tls: true,
                https_domain: Some(NAME.into()),
                acme,
                ..Config::default()
            },
            status: Arc::default(),
        }
    }

    /// With the keeper.
    fn kept() -> Site {
        Site::new(Some(AcmeConfig::default()))
    }

    fn put(&self, made: &Made) {
        std::fs::write(self.dir.path().join("cert.pem"), &made.chain).unwrap();
        std::fs::write(self.dir.path().join("key.pem"), &made.key).unwrap();
    }

    fn store(&self) -> Store {
        store(self.dir.path(), None)
    }

    fn listener(&self, credentials: Option<&Path>) -> Option<RustlsConfig> {
        listener(&self.config, self.dir.path(), credentials, &self.status)
    }

    /// The status, once the keeper has looked.
    async fn status_when(&self, ready: impl Fn(&CertStatus) -> bool) -> CertStatus {
        for _ in 0..1000 {
            let status = self.status.read().unwrap().clone();
            if let Some(status) = status.filter(&ready) {
                return status;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("never so: {:?}", self.status.read().unwrap());
    }

    async fn error_with(&self, credentials: Option<&Path>) -> String {
        let _listener = self.listener(credentials).unwrap();
        let status = self.status_when(|status| status.last_error.is_some()).await;
        assert_eq!(status.expires, None);
        status.last_error.unwrap()
    }
}

/// Whether a browser that trusts only `made` gets in for `name`.
async fn shows(listener: &RustlsConfig, name: &str, made: &Made) -> bool {
    let trusted = CertificateDer::from_pem_slice(made.chain.as_bytes()).unwrap();
    connect(listener, name, trusted).await.is_ok()
}

/// What a browser that trusts only `trusted` and offers HTTP/2 too agrees on.
async fn connect(
    listener: &RustlsConfig,
    name: &str,
    trusted: CertificateDer<'static>,
) -> std::io::Result<Option<Vec<u8>>> {
    let handle = axum_server::Handle::<SocketAddr>::new();
    let server = axum_server::bind_rustls("127.0.0.1:0".parse().unwrap(), listener.clone())
        .handle(handle.clone())
        .serve(axum::Router::new().into_make_service());
    let server = tokio::spawn(server);
    let address = handle.listening().await.unwrap();

    let mut roots = rustls::RootCertStore::empty();
    roots.add(trusted).unwrap();
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut client = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
    client.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    let tcp = tokio::net::TcpStream::connect(address).await.unwrap();
    let connected = tokio_rustls::TlsConnector::from(Arc::new(client))
        .connect(name.to_string().try_into().unwrap(), tcp)
        .await;
    let agreed = connected.map(|open| open.get_ref().1.alpn_protocol().map(<[u8]>::to_vec));
    handle.shutdown();
    server.await.unwrap().unwrap();
    agreed
}

#[tokio::test]
async fn certificates_put_there_by_hand_are_shown_without_a_keeper() {
    let site = Site::new(None);
    assert!(site.listener(None).is_none(), "there is none");
    // For whatever name it is.
    let own = made("other.example.org", 5);
    site.put(&own);
    let listener = site.listener(None).unwrap();
    assert!(shows(&listener, "other.example.org", &own).await);
    let trusted = CertificateDer::from_pem_slice(own.chain.as_bytes()).unwrap();
    let agreed = connect(&listener, "other.example.org", trusted).await;
    assert_eq!(agreed.unwrap().as_deref(), Some(&b"http/1.1"[..]));
    assert_eq!(*site.status.read().unwrap(), None);
    assert!(!site.dir.path().join(SECRETS_DIR).exists());

    std::fs::remove_file(site.dir.path().join("key.pem")).unwrap();
    assert!(site.listener(None).is_none(), "there is no key");
}

#[test]
fn files_that_cannot_be_shown_say_why() {
    let site = Site::new(None);
    let files = Files {
        cert: site.dir.path().join("cert.pem"),
        key: site.dir.path().join("key.pem"),
    };
    assert!(files.load().unwrap().is_none(), "missing is no failure");
    let (one, other) = (made(NAME, 60), made(NAME, 60));
    let broken = "-----BEGIN CERTIFICATE-----\n!!!\n-----END CERTIFICATE-----\n";
    for (chain, key, why) in [
        (&one.chain[..], &other.key[..], "do not go together"),
        (&one.chain, "no key", "the private key does not parse"),
        (broken, &one.key, "the certificate does not parse"),
        ("", &one.key, "do not go together"),
    ] {
        std::fs::write(&files.cert, chain).unwrap();
        std::fs::write(&files.key, key).unwrap();
        let error = files.load().unwrap_err();
        assert!(error.contains(why), "{error}");
        assert!(site.listener(None).is_none());
    }
    // Text in some old encoding around them does no harm.
    std::fs::write(&files.cert, [b"\xe9\n", one.chain.as_bytes()].concat()).unwrap();
    std::fs::write(&files.key, &one.key).unwrap();
    assert!(files.load().unwrap().is_some());
    std::fs::remove_file(&files.key).unwrap();
    std::fs::create_dir(&files.key).unwrap();
    let error = files.load().unwrap_err();
    assert!(error.contains("key.pem: "), "{error}");
}

#[tokio::test]
async fn the_present_certificate_is_carried_over_and_none_is_asked_for() {
    let site = Site::kept();
    let present = made(NAME, 60);
    site.put(&present);
    let listener = site.listener(None).unwrap();
    // Asking for one would begin with the token that is missing here.
    let status = site.status_when(|status| status.expires.is_some()).await;
    let good = CertStatus {
        expires: Some(present.until),
        last_error: None,
    };
    assert_eq!(status, good);
    assert!(shows(&listener, NAME, &present).await);
    // By now it has looked whether one is due.
    assert_eq!(site.status_when(|_| true).await, good);
    // The version before finds its files as it left them.
    for (file, text) in [("cert.pem", &present.chain), ("key.pem", &present.key)] {
        let there = std::fs::read_to_string(site.dir.path().join(file)).unwrap();
        assert_eq!(&there, text);
    }

    // From then on the keeper's counts, not the files.
    let later = made(NAME, 80);
    site.put(&later);
    let listener = site.listener(None).unwrap();
    assert_eq!(site.status_when(|status| *status == good).await, good);
    assert!(shows(&listener, NAME, &present).await);
    assert!(!shows(&listener, NAME, &later).await);
}

#[tokio::test]
async fn a_certificate_that_is_due_stays_until_there_is_a_token() {
    let site = Site::kept();
    let old = made(NAME, 10);
    site.put(&old);
    let listener = site.listener(None).unwrap();
    let status = site.status_when(|status| status.last_error.is_some()).await;
    let expected = CertStatus {
        expires: Some(old.until),
        last_error: Some(NO_TOKEN.into()),
    };
    assert_eq!(status, expected);
    assert!(shows(&listener, NAME, &old).await);
}

#[tokio::test]
async fn files_for_another_name_are_shown_but_not_kept() {
    let site = Site::kept();
    let other = made("other.example.org", 60);
    site.put(&other);
    let listener = site.listener(None).unwrap();
    let status = site.status_when(|status| status.last_error.is_some()).await;
    assert_eq!(status.expires, None);
    assert!(shows(&listener, "other.example.org", &other).await);
    assert!(site.store().certificate(NAME).unwrap().is_none());
}

#[tokio::test]
async fn a_stand_in_is_shown_while_there_is_none() {
    let site = Site::kept();
    let listener = site.listener(None).expect("the keeper needs a listener");
    assert!(!shows(&listener, NAME, &made(NAME, 60)).await);

    let own = stand_in(NAME).unwrap();
    let trusted = own.cert[0].clone();
    let shown = Certificates {
        kept: None,
        other: Some(own),
    };
    let config = wstack_https::config(Arc::new(shown)).unwrap();
    let listener = RustlsConfig::from_config(Arc::new(config));
    connect(&listener, NAME, trusted).await.unwrap();
}

#[tokio::test]
async fn the_token_is_the_credential_of_systemd() {
    let site = Site::kept();
    assert_eq!(site.error_with(None).await, NO_TOKEN);
    // One in the store does not count where systemd gives the credentials.
    let token = wstack_https::Token::parse(&"t".repeat(24)).unwrap();
    site.store().keep_token(&token).unwrap();
    let credentials = tempfile::tempdir().unwrap();
    let there = Some(credentials.path());
    assert_eq!(store(site.dir.path(), there).token(), Ok(None));
    assert_eq!(Site::kept().error_with(there).await, NO_TOKEN);

    let credential = credentials.path().join(CREDENTIAL);
    std::fs::write(&credential, "zyxqw no token\n").unwrap();
    let site = Site::kept();
    let error = site.error_with(there).await;
    assert!(error.contains("iemmixer-cloudflare: a token is"), "{error}");
    assert!(!error.contains("zyxqw"), "{error}");
    // Something there that cannot be read is not the same as nothing.
    std::fs::remove_file(&credential).unwrap();
    std::fs::create_dir(&credential).unwrap();
    let site = Site::kept();
    let error = site.error_with(there).await;
    assert!(error.contains("iemmixer-cloudflare: "), "{error}");

    std::fs::remove_dir(&credential).unwrap();
    std::fs::write(&credential, format!("{}\n", token.secret())).unwrap();
    assert_eq!(store(site.dir.path(), there).token(), Ok(Some(token)));
}

#[tokio::test]
#[tracing_test::traced_test]
async fn a_key_without_effect_is_told() {
    let told = "contact and propagation_s have no effect";
    assert!(Site::kept().listener(None).is_some());
    assert!(!logs_contain(told));
    let site = Site::new(Some(AcmeConfig {
        propagation_s: 60,
        ..AcmeConfig::default()
    }));
    assert!(site.listener(None).is_some());
    assert!(logs_contain(told));
}

#[tokio::test]
async fn another_authority_is_told_and_never_replaced_by_lets_encrypt() {
    let site = Site::new(Some(AcmeConfig {
        directory: "https://ca.example.org/directory".into(),
        ..AcmeConfig::default()
    }));
    let present = made(NAME, 60);
    site.put(&present);
    let listener = site.listener(None).unwrap();
    let status = site.status.read().unwrap().clone().unwrap();
    let error = status.last_error.unwrap();
    assert!(error.starts_with("[acme] directory: "), "{error}");
    assert_eq!(status.expires, None);
    assert!(shows(&listener, NAME, &present).await);
    assert!(!site.dir.path().join(SECRETS_DIR).exists());
}
