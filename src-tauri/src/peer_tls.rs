use crate::config::write_json_atomic;
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use rcgen::{CertificateParams, DnType, KeyPair, PKCS_ECDSA_P256_SHA256};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{verify_tls12_signature, verify_tls13_signature};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName, UnixTime};
use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
use rustls::{DigitallySignedStruct, DistinguishedName, Error as TlsError, SignatureScheme};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::ErrorKind;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::{Arc, Mutex, Once};
use std::time::Duration;

static CRYPTO_PROVIDER_INIT: Once = Once::new();

pub fn ensure_crypto_provider() {
    CRYPTO_PROVIDER_INIT.call_once(|| {
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
}

#[derive(Debug, Clone)]
pub struct PeerConnInfo {
    pub addr: SocketAddr,
    pub cert_fingerprint: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredIdentity {
    cert_der_b64: String,
    key_der_b64: String,
}

#[derive(Clone)]
pub struct PeerIdentity {
    cert_der: Vec<u8>,
    key_der: Vec<u8>,
    #[cfg(test)]
    fingerprint: String,
}

impl PeerIdentity {
    pub fn load_or_create(path: &Path, node_id: &str) -> Result<Self, String> {
        ensure_crypto_provider();
        match fs::read(path) {
            Ok(bytes) => {
                if let Ok(stored) = serde_json::from_slice::<StoredIdentity>(&bytes) {
                    if let (Ok(cert_der), Ok(key_der)) = (
                        BASE64.decode(&stored.cert_der_b64),
                        BASE64.decode(&stored.key_der_b64),
                    ) {
                        if !cert_der.is_empty() && !key_der.is_empty() {
                            #[cfg(test)]
                            let fingerprint = cert_fingerprint_hex(&cert_der);
                            return Ok(Self {
                                cert_der,
                                key_der,
                                #[cfg(test)]
                                fingerprint,
                            });
                        }
                    }
                }
            }
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => return Err(format!("读取本机加密身份失败：{e}")),
        }

        let mut params = CertificateParams::new(vec![
            "bigscreen.local".to_string(),
            "localhost".to_string(),
        ])
        .map_err(|e| format!("初始化证书参数失败：{e}"))?;
        params
            .distinguished_name
            .push(DnType::CommonName, node_id.to_string());
        let key_pair = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256)
            .map_err(|e| format!("生成设备密钥失败：{e}"))?;
        let cert = params
            .self_signed(&key_pair)
            .map_err(|e| format!("生成设备自签名证书失败：{e}"))?;

        let cert_der = cert.der().to_vec();
        let key_der = key_pair.serialize_der();
        let stored = StoredIdentity {
            cert_der_b64: BASE64.encode(&cert_der),
            key_der_b64: BASE64.encode(&key_der),
        };
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        write_json_atomic(path, &stored).map_err(|e| format!("保存本机加密身份失败：{e}"))?;

        #[cfg(test)]
        let fingerprint = cert_fingerprint_hex(&cert_der);
        Ok(Self {
            cert_der,
            key_der,
            #[cfg(test)]
            fingerprint,
        })
    }

    #[cfg(test)]
    pub fn fingerprint(&self) -> &str {
        &self.fingerprint
    }

    fn cert_chain(&self) -> Vec<CertificateDer<'static>> {
        vec![CertificateDer::from(self.cert_der.clone())]
    }

    fn private_key(&self) -> PrivateKeyDer<'static> {
        PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(self.key_der.clone()))
    }

    pub fn server_config(&self) -> Result<Arc<rustls::ServerConfig>, String> {
        ensure_crypto_provider();
        let verifier = Arc::new(OptionalSelfSignedClientVerifier);
        let config = rustls::ServerConfig::builder()
            .with_client_cert_verifier(verifier)
            .with_single_cert(self.cert_chain(), self.private_key())
            .map_err(|e| format!("构建服务端 TLS 配置失败：{e}"))?;
        Ok(Arc::new(config))
    }

    pub fn build_pinned_client(
        &self,
        expected_fingerprint: &str,
        timeout: Duration,
    ) -> Result<reqwest::Client, String> {
        ensure_crypto_provider();
        let verifier = Arc::new(PinnedServerVerifier {
            expected_fingerprint: expected_fingerprint.to_ascii_lowercase(),
        });
        let tls_config = rustls::ClientConfig::builder()
            .dangerous()
            .with_custom_certificate_verifier(verifier)
            .with_client_auth_cert(self.cert_chain(), self.private_key())
            .map_err(|e| format!("构建客户端 mTLS 配置失败：{e}"))?;
        reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(timeout)
            .use_preconfigured_tls(tls_config)
            .build()
            .map_err(|e| format!("创建安全 HTTP 客户端失败：{e}"))
    }

    pub fn build_tofu_client(
        &self,
        timeout: Duration,
    ) -> Result<(reqwest::Client, Arc<Mutex<Option<String>>>), String> {
        Self::build_capture_client(Some(self), timeout)
    }

    pub fn build_discovery_client(
        timeout: Duration,
    ) -> Result<(reqwest::Client, Arc<Mutex<Option<String>>>), String> {
        Self::build_capture_client(None, timeout)
    }

    fn build_capture_client(
        identity: Option<&Self>,
        timeout: Duration,
    ) -> Result<(reqwest::Client, Arc<Mutex<Option<String>>>), String> {
        ensure_crypto_provider();
        let captured = Arc::new(Mutex::new(None));
        let verifier = Arc::new(CaptureServerVerifier {
            captured: captured.clone(),
        });
        let tls_config = rustls::ClientConfig::builder()
            .dangerous()
            .with_custom_certificate_verifier(verifier);
        let tls_config = if let Some(identity) = identity {
            tls_config
                .with_client_auth_cert(identity.cert_chain(), identity.private_key())
                .map_err(|e| format!("构建邀请 mTLS 配置失败：{e}"))?
        } else {
            tls_config.with_no_client_auth()
        };
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(timeout)
            .use_preconfigured_tls(tls_config)
            .build()
            .map_err(|e| format!("创建安全 HTTP 客户端失败：{e}"))?;
        Ok((client, captured))
    }
}

pub fn cert_fingerprint_hex(der: &[u8]) -> String {
    let digest = Sha256::digest(der);
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

#[derive(Debug)]
struct OptionalSelfSignedClientVerifier;

impl ClientCertVerifier for OptionalSelfSignedClientVerifier {
    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }

    fn offer_client_auth(&self) -> bool {
        true
    }

    fn client_auth_mandatory(&self) -> bool {
        false
    }

    fn verify_client_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _now: UnixTime,
    ) -> Result<ClientCertVerified, TlsError> {
        if end_entity.as_ref().is_empty() {
            return Err(TlsError::General("empty client certificate".into()));
        }
        Ok(ClientCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        verify_tls12_signature(
            message,
            cert,
            dss,
            &rustls::crypto::ring::default_provider().signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        verify_tls13_signature(
            message,
            cert,
            dss,
            &rustls::crypto::ring::default_provider().signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        rustls::crypto::ring::default_provider()
            .signature_verification_algorithms
            .supported_schemes()
    }
}

#[derive(Debug)]
struct PinnedServerVerifier {
    expected_fingerprint: String,
}

impl ServerCertVerifier for PinnedServerVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, TlsError> {
        let actual = cert_fingerprint_hex(end_entity.as_ref());
        if actual != self.expected_fingerprint {
            return Err(TlsError::General(
                "peer TLS certificate fingerprint mismatch".into(),
            ));
        }
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        verify_tls12_signature(
            message,
            cert,
            dss,
            &rustls::crypto::ring::default_provider().signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        verify_tls13_signature(
            message,
            cert,
            dss,
            &rustls::crypto::ring::default_provider().signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        rustls::crypto::ring::default_provider()
            .signature_verification_algorithms
            .supported_schemes()
    }
}

#[derive(Debug)]
struct CaptureServerVerifier {
    captured: Arc<Mutex<Option<String>>>,
}

impl ServerCertVerifier for CaptureServerVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, TlsError> {
        let actual = cert_fingerprint_hex(end_entity.as_ref());
        let mut guard = self.captured.lock().unwrap();
        if let Some(prev) = guard.as_ref() {
            if prev != &actual {
                return Err(TlsError::General(
                    "peer TLS certificate changed during invite".into(),
                ));
            }
        } else {
            *guard = Some(actual);
        }
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        verify_tls12_signature(
            message,
            cert,
            dss,
            &rustls::crypto::ring::default_provider().signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        verify_tls13_signature(
            message,
            cert,
            dss,
            &rustls::crypto::ring::default_provider().signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        rustls::crypto::ring::default_provider()
            .signature_verification_algorithms
            .supported_schemes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_persists_fingerprint_across_reloads() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("peer_identity.json");
        let first = PeerIdentity::load_or_create(&path, "node-1").unwrap();
        assert_eq!(first.fingerprint().len(), 64);
        let second = PeerIdentity::load_or_create(&path, "node-1").unwrap();
        assert_eq!(first.fingerprint(), second.fingerprint());
    }
}
