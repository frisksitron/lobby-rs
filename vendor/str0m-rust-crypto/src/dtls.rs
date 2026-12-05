//! DTLS implementation using dimpl with RustCrypto backend.
//!
//! lobby-rs patch: the certificate is generated here with RustCrypto instead of dimpl's rcgen
//! helper (which needs aws-lc), and the dimpl config names the RustCrypto provider.

use std::sync::Arc;
use std::time::Instant;

use str0m_proto::crypto::CryptoError;
use str0m_proto::crypto::DtlsVersion;
use str0m_proto::crypto::dtls::ProtocolVersion;
use str0m_proto::crypto::dtls::{DtlsCert, DtlsImplError, DtlsInstance, DtlsOutput, DtlsProvider};

// ============================================================================
// DTLS Provider Implementation
// ============================================================================

#[derive(Debug)]
pub(super) struct RustCryptoDtlsProvider;

impl DtlsProvider for RustCryptoDtlsProvider {
    fn generate_certificate(&self) -> Option<DtlsCert> {
        match self_signed_p256() {
            Ok(cert) => Some(cert),
            Err(e) => {
                // str0m turns `None` into its own error; say why here.
                eprintln!("str0m-rust-crypto: certificate generation failed: {e}");
                None
            }
        }
    }

    fn new_dtls(
        &self,
        cert: &DtlsCert,
        now: Instant,
        dtls_version: DtlsVersion,
        mtu: Option<usize>,
    ) -> Result<Box<dyn DtlsInstance>, CryptoError> {
        let dimpl_cert = dimpl::DtlsCertificate {
            certificate: cert.certificate.clone(),
            private_key: cert.private_key.clone(),
        };

        // Create a default dimpl Config with RustCrypto crypto provider
        // ICE verifies return routability before DTLS, making server cookies redundant.
        let mut builder = dimpl::Config::builder()
            .with_crypto_provider(dimpl::crypto::rust_crypto::default_provider())
            .use_server_cookie(false);
        if let Some(mtu) = mtu {
            builder = builder.mtu(mtu);
        }
        if self.is_test() {
            // We need the DTLS impl to be deterministic for the BWE tests.
            builder = builder.dangerously_set_rng_seed(42);
        }

        let config = builder
            .build()
            .map_err(|e| CryptoError::Other(format!("dimpl config creation failed: {}", e)))?;

        let config = Arc::new(config);
        let dtls = match dtls_version {
            DtlsVersion::Dtls12 => dimpl::Dtls::new_12(config, dimpl_cert, now),
            DtlsVersion::Dtls13 => dimpl::Dtls::new_13(config, dimpl_cert, now),
            DtlsVersion::Auto => dimpl::Dtls::new_auto(config, dimpl_cert, now),
            _ => {
                return Err(CryptoError::Other(format!(
                    "Unsupported DTLS version: {dtls_version}"
                )));
            }
        };

        Ok(Box::new(RustCryptoDtlsInstance { dtls }))
    }
}

/// A self-signed ECDSA P-256 certificate for DTLS, like dimpl's rcgen helper makes: subject and
/// issuer `O=DTLS, CN=DTLS Peer`, valid for a year, a random 128-bit serial (Firefox requires
/// serials to be unique across processes: str0m issue 517). The peer checks it only against the
/// SDP fingerprint and the handshake signature.
fn self_signed_p256() -> Result<DtlsCert, String> {
    use std::str::FromStr as _;

    use p256::ecdsa::{DerSignature, SigningKey};
    use p256::elliptic_curve::Generate as _;
    use p256::pkcs8::EncodePrivateKey as _;
    use x509_cert::builder::{Builder as _, CertificateBuilder, profile::BuilderProfile};
    use x509_cert::der::Encode as _;
    use x509_cert::ext::Extension;
    use x509_cert::spki::{SubjectPublicKeyInfoOwned, SubjectPublicKeyInfoRef};
    use x509_cert::{TbsCertificate, name::Name, serial_number::SerialNumber, time::Validity};

    struct DtlsProfile(Name);

    impl BuilderProfile for DtlsProfile {
        fn get_issuer(&self, _subject: &Name) -> Name {
            self.0.clone()
        }

        fn get_subject(&self) -> Name {
            self.0.clone()
        }

        fn build_extensions(
            &self,
            _spk: SubjectPublicKeyInfoRef<'_>,
            _issuer_spk: SubjectPublicKeyInfoRef<'_>,
            _tbs: &TbsCertificate,
        ) -> x509_cert::builder::Result<Vec<Extension>> {
            Ok(Vec::new())
        }
    }

    const ONE_YEAR: std::time::Duration = std::time::Duration::from_secs(365 * 24 * 3600);

    let key = SigningKey::try_generate().map_err(|e| e.to_string())?;
    let spki = SubjectPublicKeyInfoOwned::from_key(key.verifying_key()).map_err(|e| e.to_string())?;
    let mut serial = [0u8; 16];
    getrandom::fill(&mut serial).map_err(|e| e.to_string())?;
    // DER INTEGERs are signed: keep it positive and non-zero.
    serial[0] = (serial[0] & 0x7f) | 0x01;
    let name = Name::from_str("O=DTLS,CN=DTLS Peer").map_err(|e| e.to_string())?;
    let builder = CertificateBuilder::new(
        DtlsProfile(name),
        SerialNumber::new(&serial).map_err(|e| e.to_string())?,
        Validity::from_now(ONE_YEAR).map_err(|e| e.to_string())?,
        spki,
    )
    .map_err(|e| e.to_string())?;
    let cert = builder
        .build::<_, DerSignature>(&key)
        .map_err(|e| e.to_string())?;
    Ok(DtlsCert {
        certificate: cert.to_der().map_err(|e| e.to_string())?,
        private_key: key
            .to_pkcs8_der()
            .map_err(|e| e.to_string())?
            .as_bytes()
            .to_vec(),
    })
}

// ============================================================================
// DTLS Instance Wrapper
// ============================================================================

struct RustCryptoDtlsInstance {
    dtls: dimpl::Dtls,
}

impl std::fmt::Debug for RustCryptoDtlsInstance {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RustCryptoDtlsInstance").finish()
    }
}

impl DtlsInstance for RustCryptoDtlsInstance {
    fn set_active(&mut self, active: bool) {
        self.dtls.set_active(active);
    }

    fn handle_packet(&mut self, packet: &[u8]) -> Result<(), DtlsImplError> {
        self.dtls.handle_packet(packet)
    }

    fn poll_output<'a>(&mut self, buf: &'a mut [u8]) -> DtlsOutput<'a> {
        self.dtls.poll_output(buf)
    }

    fn handle_timeout(&mut self, now: Instant) -> Result<(), DtlsImplError> {
        self.dtls.handle_timeout(now)
    }

    fn send_application_data(&mut self, data: &[u8]) -> Result<usize, DtlsImplError> {
        self.dtls.send_application_data(data)
    }

    fn is_active(&self) -> bool {
        self.dtls.is_active()
    }

    fn protocol_version(&self) -> Option<ProtocolVersion> {
        self.dtls.protocol_version()
    }

    fn is_closing(&self) -> bool {
        self.dtls.is_closing()
    }

    fn is_closed(&self) -> bool {
        self.dtls.is_closed()
    }

    fn close(&mut self) -> Result<(), DtlsImplError> {
        self.dtls.close()
    }
}
