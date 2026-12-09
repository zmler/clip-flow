use std::fs;
use std::path::Path;
use std::sync::Arc;

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime};
use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
use rustls::{DigitallySignedStruct, DistinguishedName, SignatureScheme};
use sha2::{Digest, Sha256};
use tokio_rustls::TlsAcceptor;

const CERT_FILE: &str = "cert.pem";
const KEY_FILE: &str = "key.pem";
const SERVER_NAME: &str = "clipflow.local";

/// 设备身份安全上下文：自签名证书 + 双向 TLS（配对阶段接受任意证书，配对后固定指纹）
pub struct SecurityContext {
    pub fingerprint: String,
    pub client_config: Arc<rustls::ClientConfig>,
    acceptor: TlsAcceptor,
}

impl SecurityContext {
    pub fn acceptor(&self) -> TlsAcceptor {
        self.acceptor.clone()
    }

    pub fn server_name(&self) -> ServerName<'static> {
        ServerName::try_from(SERVER_NAME).expect("固定服务名合法")
    }
}

/// 加载或首次生成本机自签名证书，并构建 TLS 配置
#[allow(deprecated)]
pub fn init(dir: &Path) -> Result<SecurityContext, Box<dyn std::error::Error>> {
    fs::create_dir_all(dir)?;
    let cert_path = dir.join(CERT_FILE);
    let key_path = dir.join(KEY_FILE);

    if !cert_path.exists() || !key_path.exists() {
        let generated = rcgen::generate_simple_self_signed(vec![SERVER_NAME.to_string()])?;
        fs::write(&cert_path, generated.cert.pem())?;
        fs::write(&key_path, generated.key_pair.serialize_pem())?;
        tracing::info!(dir = %dir.display(), "已生成本机自签名证书");
    }

    let cert_bytes = fs::read(&cert_path)?;
    let certs: Vec<CertificateDer<'static>> = rustls_pemfile::certs(&mut cert_bytes.as_slice())
        .collect::<Result<Vec<_>, _>>()?;
    let key_bytes = fs::read(&key_path)?;
    let key: PrivateKeyDer<'static> =
        rustls_pemfile::private_key(&mut key_bytes.as_slice())?.ok_or("TLS 私钥缺失")?;

    let fingerprint = fingerprint_of(
        certs
            .first()
            .ok_or("TLS 证书为空")?
            .as_ref(),
    );

    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let server_config = rustls::ServerConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()?
        .with_client_cert_verifier(Arc::new(AcceptAnyClientCert))
        .with_single_cert(certs.clone(), key.clone_key())?;
    let client_config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(AcceptAnyServerCert))
        .with_client_auth_cert(certs, key)?;

    let acceptor = TlsAcceptor::from(Arc::new(server_config.clone()));

    Ok(SecurityContext {
        fingerprint,
        client_config: Arc::new(client_config),
        acceptor,
    })
}

/// SHA-256 证书指纹（小写十六进制）
pub fn fingerprint_of(cert_der: &[u8]) -> String {
    let digest = Sha256::digest(cert_der);
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// 从 TLS 会话取得对端证书指纹
pub fn peer_fingerprint(certs: Option<&[CertificateDer<'static>]>) -> Option<String> {
    certs
        .and_then(|list| list.first())
        .map(|cert| fingerprint_of(cert.as_ref()))
}

/// 指纹短码：前 8 位大写，按 4-4 分组，用于用户肉眼核对
pub fn short_code(fingerprint: &str) -> String {
    let head: String = fingerprint.chars().take(8).collect::<String>().to_uppercase();
    if head.len() == 8 {
        format!("{}-{}", &head[..4], &head[4..])
    } else {
        head
    }
}

#[allow(deprecated)]
fn provider_schemes() -> Vec<SignatureScheme> {
    rustls::crypto::ring::default_provider()
        .signature_verification_algorithms
        .supported_schemes()
}

#[derive(Debug)]
struct AcceptAnyServerCert;

impl ServerCertVerifier for AcceptAnyServerCert {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn verify_tls13_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        provider_schemes()
    }
}

#[derive(Debug)]
struct AcceptAnyClientCert;

impl ClientCertVerifier for AcceptAnyClientCert {
    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }

    fn verify_client_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _now: UnixTime,
    ) -> Result<ClientCertVerified, rustls::Error> {
        Ok(ClientCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn verify_tls13_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        provider_schemes()
    }
}
