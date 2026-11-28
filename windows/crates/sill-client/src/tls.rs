//! TLS 1.3 to a Sill host as a device (upstream `RemoteTLS.swift`'s client side, `DeviceTLS`):
//! this device's own P-256 key in a self-signed certificate (the same shape the host makes,
//! `sill_net::cert`), SNI `sill`, one ALPN, no tickets or resumption, and the host's key checked
//! by its SPKI fingerprint alone: pinned for a session, seen and kept for pairing by code (the
//! proofs then bind both keys).

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{verify_tls13_signature_with_raw_key, WebPkiSupportedAlgorithms};
use rustls::pki_types::{CertificateDer, ServerName, SubjectPublicKeyInfoDer, UnixTime};
use rustls::{ClientConfig, DigitallySignedStruct, Error, SignatureScheme};
use sill_pairing::{spki, SERVER_NAME};
use sill_store::Identity;
use std::sync::{Arc, Mutex};
use tokio::net::TcpStream;
use tokio_rustls::client::TlsStream;

/// The host's key: the pin to hold it to (`None`: any key, pairing by code), and the one seen.
#[derive(Debug)]
pub struct HostPin {
    expected: Option<[u8; 32]>,
    seen: Mutex<Option<[u8; 32]>>,
}

impl HostPin {
    pub fn new(expected: Option<[u8; 32]>) -> Arc<HostPin> {
        Arc::new(HostPin { expected, seen: Mutex::new(None) })
    }

    /// The fingerprint of the key the host presented.
    pub fn seen(&self) -> Option<[u8; 32]> {
        *self.seen.lock().unwrap()
    }
}

#[derive(Debug)]
struct WrongKey;
impl std::fmt::Display for WrongKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the host's key is not the one paired with")
    }
}
impl std::error::Error for WrongKey {}

fn algorithms() -> WebPkiSupportedAlgorithms {
    rustls::crypto::ring::default_provider().signature_verification_algorithms
}

impl ServerCertVerifier for HostPin {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        let point = sill_net::cert::p256_point(end_entity)
            .ok_or_else(|| Error::General("the host's certificate has no P-256 key".into()))?;
        let fp = spki::spki_fingerprint(&point);
        *self.seen.lock().unwrap() = Some(fp);
        match self.expected {
            Some(pin) if pin != fp => {
                Err(Error::InvalidCertificate(rustls::CertificateError::Other(rustls::OtherError(Arc::new(WrongKey)))))
            }
            _ => Ok(ServerCertVerified::assertion()),
        }
    }

    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        Err(Error::PeerIncompatible(rustls::PeerIncompatible::Tls12NotOffered))
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        let point = sill_net::cert::p256_point(cert).ok_or_else(|| Error::General("no P-256 key".into()))?;
        let spki_der = spki::spki_der(&point);
        verify_tls13_signature_with_raw_key(
            message,
            &SubjectPublicKeyInfoDer::from(spki_der.as_slice()),
            dss,
            &algorithms(),
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        vec![SignatureScheme::ECDSA_NISTP256_SHA256]
    }
}

/// The client configuration for one connection: this device's key, one ALPN, the pin.
pub fn client_config(identity: &Identity, alpn: &str, pin: Arc<HostPin>) -> Result<Arc<ClientConfig>, String> {
    let cert = sill_net::cert::make(identity, sill_store::random)?;
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut c = ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|e| e.to_string())?
        .dangerous()
        .with_custom_certificate_verifier(pin)
        .with_client_auth_cert(cert.chain, cert.key)
        .map_err(|e| e.to_string())?;
    c.alpn_protocols = vec![alpn.as_bytes().to_vec()];
    c.resumption = rustls::client::Resumption::disabled();
    c.enable_early_data = false;
    Ok(Arc::new(c))
}

/// TCP and TLS to `host:port` with `alpn`. Fails if the host does not choose `alpn` or its key is
/// not `pin`'s. Returns the stream and the host's fingerprint.
pub async fn connect(
    identity: &Identity,
    host: &str,
    port: u16,
    alpn: &str,
    pin: Option<[u8; 32]>,
) -> Result<(TlsStream<TcpStream>, [u8; 32]), String> {
    let hp = HostPin::new(pin);
    let config = client_config(identity, alpn, hp.clone())?;
    let tcp = tokio::time::timeout(std::time::Duration::from_secs(10), TcpStream::connect((host, port)))
        .await
        .map_err(|_| format!("{host}:{port} did not answer in 10 s"))?
        .map_err(|e| format!("{host}:{port}: {e}"))?;
    let _ = tcp.set_nodelay(true);
    let name = ServerName::try_from(SERVER_NAME).map_err(|e| e.to_string())?;
    let tls = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        tokio_rustls::TlsConnector::from(config).connect(name, tcp),
    )
    .await
    .map_err(|_| "the TLS handshake took more than 10 s".to_string())?
    .map_err(|e| describe(&e))?;
    let chosen = tls.get_ref().1.alpn_protocol().map(|a| String::from_utf8_lossy(a).into_owned());
    if chosen.as_deref() != Some(alpn) {
        return Err(format!("the host chose ALPN {chosen:?}, not {alpn}"));
    }
    let fp = hp.seen().ok_or("the host presented no key")?;
    Ok((tls, fp))
}

/// A TLS failure in words a person reads: the host's refusal alert (`certificate_unknown`) means
/// "not paired" (upstream `RemoteDialPolicy.classify`).
pub fn describe(e: &std::io::Error) -> String {
    let t = e.to_string();
    if t.contains("CertificateUnknown") || t.contains("certificate unknown") {
        "the host refused this device: not paired (or the pairing window is closed)".into()
    } else if t.contains("not the one paired with") {
        "the host's key is not the one paired with: a different computer answered".into()
    } else {
        t
    }
}
