use std::fs::File;
use std::io;
use std::io::BufReader;
use std::path::PathBuf;
use std::str::FromStr as _;
use std::sync::{Arc, LazyLock, Mutex, PoisonError};

use deadpool_postgres::tokio_postgres::config::SslMode;
use deadpool_postgres::tokio_postgres::{Config, NoTls};
use regex::Regex;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::client::{ResolvesClientCert, WebPkiServerVerifier};
use rustls::crypto::{CryptoProvider, aws_lc_rs, verify_tls12_signature, verify_tls13_signature};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::sign::CertifiedKey;
use rustls::{CertificateError, DigitallySignedStruct, Error, InconsistentKeys, SignatureScheme};
use rustls_native_certs::load_native_certs;
use rustls_pemfile::Item;
use tokio_postgres_rustls::MakeRustlsConnect;
use tracing::{info, warn};

use crate::tiles::postgres::PostgresError::{
    BadConnectionString, CannotLoadRoots, CannotOpenCert, CannotParseCert, CannotUseClientKey, InvalidPrivateKey,
    UnknownSslMode,
};
use crate::tiles::postgres::PostgresResult;

/// Pool TLS settings (`NoTls` or rustls), cloned for query cancel.
///
/// Cancel opens a new connection, so it needs the same connector the pool uses.
#[derive(Clone)]
pub enum PgTlsConnector {
    NoTls(NoTls),
    Rustls(MakeRustlsConnect),
}

impl Default for PgTlsConnector {
    fn default() -> Self {
        Self::NoTls(NoTls)
    }
}

/// A temporary workaround for <https://github.com/sfackler/rust-postgres/pull/988>
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SslModeOverride {
    Unmodified(SslMode),
    VerifyCa,
    VerifyFull,
}

/// Special treatment for sslmode=verify-ca & sslmode=verify-full - if found, replace them with sslmode=require
pub fn parse_conn_str(conn_str: &str) -> PostgresResult<(Config, SslModeOverride)> {
    static RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?P<before>(^|\?|&| )sslmode=)(?P<mode>verify-(ca|full))(?P<after>$|&| )")
            .expect("the regex is valid")
    });
    let mut mode = SslModeOverride::Unmodified(SslMode::Disable);

    let pg_cfg = if let Some(captures) = RE.captures(conn_str) {
        mode = if &captures["mode"] == "verify-ca" {
            SslModeOverride::VerifyCa
        } else {
            SslModeOverride::VerifyFull
        };
        let conn_str = RE.replace(conn_str, "${before}require${after}");
        Config::from_str(conn_str.as_ref())
    } else {
        Config::from_str(conn_str)
    };
    let mut pg_cfg = pg_cfg.map_err(|e| BadConnectionString(e, conn_str.into()))?;
    if let SslModeOverride::Unmodified(_) = mode {
        mode = SslModeOverride::Unmodified(pg_cfg.get_ssl_mode());
    }
    let crate_ver = env!("CARGO_PKG_VERSION");
    if pg_cfg.get_application_name().is_none() {
        let pid = std::process::id();
        pg_cfg.application_name(format!("Martin v{crate_ver} - pid={pid}"));
    }
    Ok((pg_cfg, mode))
}

#[derive(Debug)]
struct NoCertificateVerification;

impl ServerCertVerifier for NoCertificateVerification {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        verify_tls12_signature(
            message,
            cert,
            dss,
            &aws_lc_rs::default_provider().signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        verify_tls13_signature(
            message,
            cert,
            dss,
            &aws_lc_rs::default_provider().signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        aws_lc_rs::default_provider()
            .signature_verification_algorithms
            .supported_schemes()
    }
}

/// Verifies the certificate chain against the configured roots but accepts a hostname mismatch.
///
/// This implements the semantics of `sslmode=verify-ca`, which checks that the server certificate
/// is signed by a trusted CA while skipping the hostname check performed by `verify-full`.
/// See <https://www.postgresql.org/docs/current/libpq-ssl.html#LIBQ-SSL-CERTIFICATES>.
#[derive(Debug)]
struct NoHostnameVerification(Arc<WebPkiServerVerifier>);

impl ServerCertVerifier for NoHostnameVerification {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp_response: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        match self
            .0
            .verify_server_cert(end_entity, intermediates, server_name, ocsp_response, now)
        {
            Err(Error::InvalidCertificate(
                CertificateError::NotValidForName | CertificateError::NotValidForNameContext { .. },
            )) => Ok(ServerCertVerified::assertion()),
            other => other,
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        self.0.verify_tls12_signature(message, cert, dss)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        self.0.verify_tls13_signature(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.supported_verify_schemes()
    }
}

fn cert_reader(file: &PathBuf) -> PostgresResult<BufReader<File>> {
    Ok(BufReader::new(
        File::open(file).map_err(|e| CannotOpenCert(e, file.clone()))?,
    ))
}

#[derive(Debug)]
struct ReloadingClientCertResolver {
    cert: PathBuf,
    key: PathBuf,
    provider: Arc<CryptoProvider>,
    current: Mutex<Arc<CertifiedKey>>,
}

impl ReloadingClientCertResolver {
    fn new(cert: PathBuf, key: PathBuf, provider: Arc<CryptoProvider>) -> PostgresResult<Self> {
        let initial = load_client_cert(&cert, &key, &provider)?;
        Ok(Self {
            cert,
            key,
            provider,
            current: Mutex::new(Arc::new(initial)),
        })
    }

    fn load(&self) -> PostgresResult<CertifiedKey> {
        load_client_cert(&self.cert, &self.key, &self.provider)
    }

    fn reload(&self) -> PostgresResult<CertifiedKey> {
        match self.load() {
            Err(CannotUseClientKey {
                source: Error::InconsistentKeys(InconsistentKeys::KeyMismatch),
                ..
            }) if self.cert != self.key => self.load(),
            other => other,
        }
    }
}

fn load_client_cert(cert: &PathBuf, key: &PathBuf, provider: &CryptoProvider) -> PostgresResult<CertifiedKey> {
    let (certs, private_key) = if cert == key {
        let mut reader = cert_reader(key)?;
        let mut certs = Vec::new();
        let mut parsed_key = None;
        for item in rustls_pemfile::read_all(&mut reader) {
            match item.map_err(|e| CannotParseCert(e, key.clone()))? {
                Item::X509Certificate(c) => certs.push(c),
                Item::Pkcs1Key(k) => {
                    parsed_key.get_or_insert_with(|| k.into());
                }
                Item::Pkcs8Key(k) => {
                    parsed_key.get_or_insert_with(|| k.into());
                }
                Item::Sec1Key(k) => {
                    parsed_key.get_or_insert_with(|| k.into());
                }
                #[expect(
                    clippy::match_same_arms,
                    reason = "Item is non_exhaustive; explicit variants avoid wildcard_enum_match_arm"
                )]
                Item::SubjectPublicKeyInfo(_) | Item::Crl(_) | Item::Csr(_) => {}
                _ => {}
            }
        }
        let parsed_key = parsed_key.ok_or_else(|| InvalidPrivateKey(key.clone()))?;
        (certs, parsed_key)
    } else {
        let parsed_key = rustls_pemfile::private_key(&mut cert_reader(key)?)
            .map_err(|e| CannotParseCert(e, key.clone()))?
            .ok_or_else(|| InvalidPrivateKey(key.clone()))?;
        let certs = rustls_pemfile::certs(&mut cert_reader(cert)?)
            .collect::<Result<Vec<_>, io::Error>>()
            .map_err(|e| CannotParseCert(e, cert.clone()))?;
        (certs, parsed_key)
    };
    CertifiedKey::from_der(certs, private_key, provider).map_err(|source| CannotUseClientKey {
        source,
        cert: cert.clone(),
        key: key.clone(),
    })
}

impl ResolvesClientCert for ReloadingClientCertResolver {
    fn resolve(&self, _root_hint_subjects: &[&[u8]], _sigschemes: &[SignatureScheme]) -> Option<Arc<CertifiedKey>> {
        let mut current = self.current.lock().unwrap_or_else(PoisonError::into_inner);
        match self.reload() {
            Ok(pair) => {
                let pair = Arc::new(pair);
                *current = Arc::clone(&pair);
                Some(pair)
            }
            Err(error) => {
                warn!(%error, "Cannot reload PostgreSQL client credentials; keeping previous certificate");
                Some(Arc::clone(&current))
            }
        }
    }

    fn has_certs(&self) -> bool {
        true
    }
}

/// The process-wide rustls crypto provider, installing aws-lc-rs as the default if none is set.
///
/// Normal martin startup installs it with `martin::init_aws_lc_tls` (the FIPS module with the
/// `fips` feature). `make_connector` can also run without that, e.g. in tests.
fn rustls_provider() -> Arc<CryptoProvider> {
    if CryptoProvider::get_default().is_none() {
        // Losing a race to another thread that installs one is fine.
        let _ = aws_lc_rs::default_provider().install_default();
    }
    Arc::clone(CryptoProvider::get_default().expect("a rustls crypto provider is installed"))
}

pub fn make_connector(
    ssl_cert: Option<&PathBuf>,
    ssl_key: Option<&PathBuf>,
    ssl_root_cert: Option<&PathBuf>,
    ssl_mode: SslModeOverride,
) -> PostgresResult<MakeRustlsConnect> {
    Ok(MakeRustlsConnect::new(client_config(
        ssl_cert,
        ssl_key,
        ssl_root_cert,
        ssl_mode,
    )?))
}

/// The rustls configuration `make_connector` wraps: roots, client auth and the verifier for `ssl_mode`.
fn client_config(
    ssl_cert: Option<&PathBuf>,
    ssl_key: Option<&PathBuf>,
    ssl_root_cert: Option<&PathBuf>,
    ssl_mode: SslModeOverride,
) -> PostgresResult<rustls::ClientConfig> {
    let provider = rustls_provider();

    let (verify_ca, verify_hostname) = match ssl_mode {
        SslModeOverride::Unmodified(mode) => match mode {
            SslMode::Disable | SslMode::Prefer => (false, false),
            SslMode::Require => match ssl_root_cert {
                // If a root CA file exists, the behavior of sslmode=require will be the same as
                // that of verify-ca, meaning the server certificate is validated against the CA.
                // For more details, check out the note about backwards compatibility in
                // https://postgresql.org/docs/current/libpq-ssl.html#LIBQ-SSL-CERTIFICATES
                // See also notes in
                // https://github.com/sfu-db/connector-x/blob/b26f3b73714259dc55010f2233e663b64d24f1b1/connectorx/src/sources/postgres/connection.rs#L25
                Some(_) => (true, false),
                None => (false, false),
            },
            _ => return Err(UnknownSslMode(mode)),
        },
        SslModeOverride::VerifyCa => (true, false),
        SslModeOverride::VerifyFull => (true, true),
    };

    let mut roots = rustls::RootCertStore::empty();

    if let Some(file) = ssl_root_cert {
        for cert in rustls_pemfile::certs(&mut cert_reader(file)?) {
            roots.add(cert.map_err(|e| CannotParseCert(e, file.clone()))?)?;
        }
        info!(postgres.sslrootcert = %file.display(), "Using root certificate");
    }

    if verify_ca {
        let certs = load_native_certs();
        if !certs.errors.is_empty() {
            return Err(CannotLoadRoots(certs.errors));
        }
        for cert in certs.certs {
            roots.add(cert)?;
        }
    }

    let roots = Arc::new(roots);
    let builder = rustls::ClientConfig::builder_with_provider(Arc::clone(&provider))
        .with_safe_default_protocol_versions()?
        .with_root_certificates(Arc::clone(&roots));

    let mut builder = if let (Some(cert), Some(key)) = (ssl_cert, ssl_key) {
        let resolver = ReloadingClientCertResolver::new(cert.clone(), key.clone(), Arc::clone(&provider))?;
        let mut config = builder.with_client_cert_resolver(Arc::new(resolver));
        // A resumed session could bypass client certificate selection after rotation.
        config.resumption = rustls::client::Resumption::disabled();
        config
    } else {
        if ssl_cert.is_some() || ssl_key.is_some() {
            warn!(
                "SSL client certificate and key files must be set to use client certificate with Postgres. Only one of them was set."
            );
        }
        builder.with_no_client_auth()
    };

    if !verify_ca {
        builder
            .dangerous()
            .set_certificate_verifier(Arc::new(NoCertificateVerification));
    } else if !verify_hostname {
        let verifier = WebPkiServerVerifier::builder_with_provider(roots, provider).build()?;
        builder
            .dangerous()
            .set_certificate_verifier(Arc::new(NoHostnameVerification(verifier)));
    }

    Ok(builder)
}

#[cfg(test)]
mod tests {
    use deadpool_postgres::tokio_postgres::config::Host;

    use super::*;

    #[test]
    fn parses_conn_str() {
        let (cfg, mode) = parse_conn_str("postgres://user:password@localhost:5432/dbname").unwrap();
        assert_eq!(cfg.get_hosts(), &vec![Host::Tcp("localhost".to_owned())]);
        assert_eq!(cfg.get_ports(), &vec![5432]);
        assert_eq!(cfg.get_user(), Some("user"));
        assert_eq!(cfg.get_dbname(), Some("dbname"));
        assert_eq!(cfg.get_password(), Some(b"password".as_ref()));
        assert_eq!(cfg.get_ssl_mode(), SslMode::Prefer);
        assert_eq!(mode, SslModeOverride::Unmodified(SslMode::Prefer));

        let (cfg, mode) = parse_conn_str("postgres://localhost:5432/db?sslmode=verify-ca").unwrap();
        assert_eq!(cfg.get_ssl_mode(), SslMode::Require);
        assert_eq!(mode, SslModeOverride::VerifyCa);

        let conn = "postgres://localhost:5432?sslmode=verify-full";
        let (cfg, mode) = parse_conn_str(conn).unwrap();
        assert_eq!(cfg.get_ssl_mode(), SslMode::Require);
        assert_eq!(mode, SslModeOverride::VerifyFull);

        let conn = "postgres://localhost:5432?sslmode=verify-full&connect_timeout=5";
        let (cfg, mode) = parse_conn_str(conn).unwrap();
        assert_eq!(cfg.get_ssl_mode(), SslMode::Require);
        assert_eq!(mode, SslModeOverride::VerifyFull);

        let conn = "host=localhost sslmode=verify-full";
        let (cfg, mode) = parse_conn_str(conn).unwrap();
        assert_eq!(cfg.get_ssl_mode(), SslMode::Require);
        assert_eq!(mode, SslModeOverride::VerifyFull);

        let conn = "sslmode=verify-ca host=localhost";
        let (cfg, mode) = parse_conn_str(conn).unwrap();
        assert_eq!(cfg.get_ssl_mode(), SslMode::Require);
        assert_eq!(mode, SslModeOverride::VerifyCa);
    }

    #[test]
    fn bad_conn_str_is_reported() {
        let err = parse_conn_str("postgres://localhost:notaport/db").unwrap_err();
        assert!(matches!(err, BadConnectionString(..)), "{err}");
    }

    #[test]
    fn default_connector_is_plain() {
        assert!(matches!(PgTlsConnector::default(), PgTlsConnector::NoTls(_)));
    }

    struct Pki {
        ca: rcgen::Certificate,
        issuer: rcgen::Issuer<'static, rcgen::KeyPair>,
        server: rcgen::Certificate,
        server_key: rcgen::KeyPair,
    }

    fn pki(hostname: &str) -> Pki {
        use rcgen::{BasicConstraints, CertificateParams, IsCa, Issuer, KeyPair, KeyUsagePurpose};

        let ca_key = KeyPair::generate().unwrap();
        let mut ca_params = CertificateParams::new(Vec::<String>::new()).unwrap();
        ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        ca_params.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
        let ca = ca_params.self_signed(&ca_key).unwrap();
        let issuer = Issuer::new(ca_params, ca_key);

        let server_key = KeyPair::generate().unwrap();
        let server_params = CertificateParams::new(vec![hostname.to_owned()]).unwrap();
        let server = server_params.signed_by(&server_key, &issuer).unwrap();
        Pki {
            ca,
            issuer,
            server,
            server_key,
        }
    }

    fn native_roots_are_loadable() -> bool {
        let errors = load_native_certs().errors;
        if !errors.is_empty() {
            warn!(error = ?errors, "skipping: the platform root certificates cannot be loaded");
        }
        errors.is_empty()
    }

    fn write_temp(contents: &str) -> tempfile::NamedTempFile {
        let mut file = tempfile::NamedTempFile::new().unwrap();
        io::Write::write_all(&mut file, contents.as_bytes()).unwrap();
        file
    }

    fn handshake(client: rustls::ClientConfig, server: &Pki, hostname: &str) -> Result<(), Error> {
        connect(Arc::new(client), server, hostname, None).map(|_| ())
    }

    fn server_config(server: &Pki, client_ca: Option<&rcgen::Certificate>) -> Arc<rustls::ServerConfig> {
        use rustls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};

        let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(server.server_key.serialize_der()));
        let provider = rustls_provider();
        let builder = rustls::ServerConfig::builder_with_provider(Arc::clone(&provider))
            .with_safe_default_protocol_versions()
            .unwrap();
        let builder = if let Some(ca) = client_ca {
            let mut roots = rustls::RootCertStore::empty();
            roots.add(ca.der().clone()).unwrap();
            let verifier = rustls::server::WebPkiClientVerifier::builder_with_provider(Arc::new(roots), provider)
                .build()
                .unwrap();
            builder.with_client_cert_verifier(verifier)
        } else {
            builder.with_no_client_auth()
        };
        Arc::new(
            builder
                .with_single_cert(vec![server.server.der().clone()], key)
                .unwrap(),
        )
    }

    #[expect(clippy::unwrap_in_result, reason = "only the handshake error is under test")]
    fn connect_with(
        client: Arc<rustls::ClientConfig>,
        server_config: Arc<rustls::ServerConfig>,
        hostname: &str,
    ) -> Result<rustls::ServerConnection, Error> {
        let mut server = rustls::ServerConnection::new(server_config).unwrap();
        let name = ServerName::try_from(hostname.to_owned()).unwrap();
        let mut client = rustls::ClientConnection::new(client, name).unwrap();

        while client.is_handshaking() || server.is_handshaking() {
            let mut wire = Vec::new();
            client.write_tls(&mut wire).unwrap();
            server.read_tls(&mut wire.as_slice()).unwrap();
            server.process_new_packets()?;
            let mut wire = Vec::new();
            server.write_tls(&mut wire).unwrap();
            client.read_tls(&mut wire.as_slice()).unwrap();
            client.process_new_packets()?;
        }
        // Deliver post-handshake messages (e.g. TLS 1.3 NewSessionTicket) to the client.
        while server.wants_write() {
            let mut wire = Vec::new();
            server.write_tls(&mut wire).unwrap();
            client.read_tls(&mut wire.as_slice()).unwrap();
            client.process_new_packets()?;
        }
        Ok(server)
    }

    fn connect(
        client: Arc<rustls::ClientConfig>,
        server: &Pki,
        hostname: &str,
        client_ca: Option<&rcgen::Certificate>,
    ) -> Result<rustls::ServerConnection, Error> {
        connect_with(client, server_config(server, client_ca), hostname)
    }

    #[test]
    fn mutual_tls_reloads_only_matching_pairs() {
        if !native_roots_are_loadable() {
            return;
        }
        let host = "postgres.internal";
        let server = pki(host);
        let issue = |key: &rcgen::KeyPair| {
            rcgen::CertificateParams::new(vec!["martin".to_owned()])
                .unwrap()
                .signed_by(key, &server.issuer)
                .unwrap()
        };
        let first_key = rcgen::KeyPair::generate().unwrap();
        let first = issue(&first_key);
        let second_key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ED25519).unwrap();
        let second = issue(&second_key);
        let ca = write_temp(&server.ca.pem());
        let dir = tempfile::tempdir().unwrap();
        let cert = dir.path().join("client.crt");
        let key = dir.path().join("client.key");
        std::fs::write(&cert, first.pem()).unwrap();
        std::fs::write(&key, first_key.serialize_pem()).unwrap();
        let config = Arc::new(
            client_config(
                Some(&cert),
                Some(&key),
                Some(&ca.path().to_path_buf()),
                SslModeOverride::VerifyFull,
            )
            .unwrap(),
        );
        let server_cfg = server_config(&server, Some(&server.ca));
        let check = |expected: &rcgen::Certificate| {
            let connection = connect_with(Arc::clone(&config), Arc::clone(&server_cfg), host).unwrap();
            assert_eq!(&connection.peer_certificates().unwrap()[0], expected.der());
            assert_eq!(connection.handshake_kind(), Some(rustls::HandshakeKind::Full));
        };
        check(&first);
        std::fs::write(&cert, second.pem()).unwrap();
        // Half-rotated pair keeps serving the last valid credentials instead of dropping connections.
        check(&first);
        std::fs::write(&key, second_key.serialize_pem()).unwrap();
        check(&second);
    }

    #[cfg(unix)]
    #[test]
    fn projected_bundle_reloads_on_symlink_swap() {
        use std::os::unix::fs::symlink;

        let first = pki("first");
        let second = pki("second");
        let dir = tempfile::tempdir().unwrap();
        let bundle = dir.path().join("bundle.pem");
        let project = |name: &str, pair: &Pki, cert_first: bool| {
            let path = dir.path().join(name);
            let contents = if cert_first {
                format!("{}{}", pair.server.pem(), pair.server_key.serialize_pem())
            } else {
                format!("{}{}", pair.server_key.serialize_pem(), pair.server.pem())
            };
            std::fs::write(&path, contents).unwrap();
            let next = dir.path().join("next");
            symlink(path, &next).unwrap();
            std::fs::rename(next, &bundle).unwrap();
        };
        project("v1", &first, false);
        let resolver =
            ReloadingClientCertResolver::new(bundle.clone(), bundle.clone(), Arc::new(aws_lc_rs::default_provider()))
                .unwrap();
        assert_eq!(&resolver.resolve(&[], &[]).unwrap().cert[0], first.server.der());
        project("v2", &second, true);
        assert_eq!(&resolver.resolve(&[], &[]).unwrap().cert[0], second.server.der());
        std::fs::write(&bundle, "not a pem bundle").unwrap();
        assert_eq!(&resolver.resolve(&[], &[]).unwrap().cert[0], second.server.der());
    }

    #[test]
    fn verify_ca_checks_the_issuer_but_not_the_hostname() {
        if !native_roots_are_loadable() {
            return;
        }
        let trusted = pki("postgres.internal");
        let ca_file = write_temp(&trusted.ca.pem());
        let ca_path = ca_file.path().to_path_buf();
        let verify_ca = || client_config(None, None, Some(&ca_path), SslModeOverride::VerifyCa).unwrap();

        handshake(verify_ca(), &trusted, "postgres.internal").unwrap();
        handshake(verify_ca(), &trusted, "db.example.com").unwrap();

        let untrusted = pki("postgres.internal");
        let err = handshake(verify_ca(), &untrusted, "postgres.internal").unwrap_err();
        assert!(matches!(err, Error::InvalidCertificate(_)), "{err}");

        let verify_full = client_config(None, None, Some(&ca_path), SslModeOverride::VerifyFull).unwrap();
        let err = handshake(verify_full, &trusted, "db.example.com").unwrap_err();
        assert!(matches!(err, Error::InvalidCertificate(_)), "{err}");
    }

    #[test]
    fn require_without_roots_trusts_any_certificate() {
        let untrusted = pki("postgres.internal");
        for mode in [
            SslModeOverride::Unmodified(SslMode::Disable),
            SslModeOverride::Unmodified(SslMode::Prefer),
            SslModeOverride::Unmodified(SslMode::Require),
        ] {
            let config = client_config(None, None, None, mode).unwrap();
            handshake(config, &untrusted, "db.example.com").unwrap_or_else(|e| panic!("{mode:?}: {e}"));
        }
    }

    #[test]
    fn require_with_roots_behaves_like_verify_ca() {
        if !native_roots_are_loadable() {
            return;
        }
        let trusted = pki("postgres.internal");
        let ca_file = write_temp(&trusted.ca.pem());
        let ca_path = ca_file.path().to_path_buf();
        let mode = SslModeOverride::Unmodified(SslMode::Require);

        let config = client_config(None, None, Some(&ca_path), mode).unwrap();
        handshake(config, &trusted, "db.example.com").unwrap();

        let untrusted = pki("postgres.internal");
        let config = client_config(None, None, Some(&ca_path), mode).unwrap();
        assert!(handshake(config, &untrusted, "postgres.internal").is_err());
    }

    #[test]
    fn connector_rejects_unusable_certificate_files() {
        let pki = pki("postgres.internal");
        let cert_file = write_temp(&pki.server.pem());
        let cert = cert_file.path().to_path_buf();
        let pkcs8_key_file = write_temp(&pki.server_key.serialize_pem());
        let pkcs8_key = pkcs8_key_file.path().to_path_buf();
        let garbage_file = write_temp("-----BEGIN CERTIFICATE-----\nnot base64!\n-----END CERTIFICATE-----\n");
        let garbage = garbage_file.path().to_path_buf();
        let missing = PathBuf::from("/definitely/not/here.pem");
        let mode = SslModeOverride::Unmodified(SslMode::Require);

        let err = client_config(Some(&cert), Some(&cert), None, mode).unwrap_err();
        assert!(matches!(err, InvalidPrivateKey(ref p) if *p == cert), "{err}");

        let err = client_config(Some(&pkcs8_key), Some(&pkcs8_key), None, mode).unwrap_err();
        assert!(matches!(err, CannotUseClientKey { .. }), "{err}");

        let other_key = write_temp(&rcgen::KeyPair::generate().unwrap().serialize_pem());
        let err = client_config(Some(&cert), Some(&other_key.path().to_path_buf()), None, mode).unwrap_err();
        assert!(matches!(err, CannotUseClientKey { .. }), "{err}");

        let err = client_config(Some(&cert), Some(&missing), None, mode).unwrap_err();
        assert!(matches!(err, CannotOpenCert(_, ref p) if *p == missing), "{err}");

        let err = client_config(None, None, Some(&missing), mode).unwrap_err();
        assert!(matches!(err, CannotOpenCert(_, ref p) if *p == missing), "{err}");

        let err = client_config(None, None, Some(&garbage), mode).unwrap_err();
        assert!(matches!(err, CannotParseCert(_, ref p) if *p == garbage), "{err}");

        make_connector(None, Some(&pkcs8_key), None, mode).expect("a lone key is ignored");
        make_connector(Some(&cert), None, None, mode).expect("a lone certificate is ignored");
    }
}
