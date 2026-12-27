//! The fake's Instance CA: signs instance CSRs the way Ever One's `:issue-identity` does (URI SAN
//! `spiffe://one.ever.co/instance/<id>`, 7 days), so a consumer can run real mTLS against the
//! certificates it gets. Generated per process; never trusted anywhere else.

use rcgen::string::Ia5String;
use rcgen::{
    BasicConstraints, CertificateParams, CertificateSigningRequestParams, CertifiedIssuer,
    DistinguishedName, DnType, ExtendedKeyUsagePurpose, IsCa, KeyPair, KeyUsagePurpose, SanType,
};
use time::{Duration, OffsetDateTime};

/// A throwaway CA.
pub(crate) struct InstanceCa {
    issuer: CertifiedIssuer<'static, KeyPair>,
}

impl std::fmt::Debug for InstanceCa {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("InstanceCa(<fake>)")
    }
}

impl InstanceCa {
    /// A fresh CA.
    pub(crate) fn new() -> Result<Self, rcgen::Error> {
        let mut params = CertificateParams::default();
        let mut name = DistinguishedName::new();
        name.push(DnType::CommonName, "platform-fake Instance CA (test only)");
        params.distinguished_name = name;
        params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        params.key_usages = vec![
            KeyUsagePurpose::KeyCertSign,
            KeyUsagePurpose::CrlSign,
            KeyUsagePurpose::DigitalSignature,
        ];
        params.not_before = OffsetDateTime::now_utc() - Duration::hours(1);
        params.not_after = OffsetDateTime::now_utc() + Duration::days(365);
        let key = KeyPair::generate()?;
        Ok(Self {
            issuer: CertifiedIssuer::self_signed(params, key)?,
        })
    }

    /// The CA certificate (PEM).
    pub(crate) fn pem(&self) -> String {
        self.issuer.pem()
    }

    /// Signs an instance CSR: the SANs are replaced by the instance's SPIFFE id, 7 days.
    pub(crate) fn sign(
        &self,
        csr_pem: &str,
        instance_id: &str,
    ) -> Result<(String, String), String> {
        let mut csr = CertificateSigningRequestParams::from_pem(csr_pem)
            .map_err(|e| format!("the CSR is not valid: {e}"))?;
        let san = Ia5String::try_from(ever_one_instance_proto::spiffe::instance_spiffe_id(
            instance_id,
        ))
        .map_err(|e| e.to_string())?;
        csr.params.subject_alt_names = vec![SanType::URI(san)];
        csr.params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ClientAuth];
        csr.params.use_authority_key_identifier_extension = true;
        csr.params.not_before = OffsetDateTime::now_utc() - Duration::minutes(5);
        csr.params.not_after = OffsetDateTime::now_utc()
            + Duration::days(i64::from(ever_one_instance_proto::spiffe::CERT_TTL_DAYS));
        let serial: [u8; 16] = ulid_bytes();
        csr.params.serial_number = Some(rcgen::SerialNumber::from_slice(&serial));
        let cert = csr.signed_by(&self.issuer).map_err(|e| e.to_string())?;
        let serial_hex = serial.iter().fold(String::with_capacity(32), |mut hex, b| {
            use std::fmt::Write as _;
            let _ = write!(hex, "{b:02x}");
            hex
        });
        Ok((cert.pem(), serial_hex))
    }
}

/// 16 bytes that differ per call (a ULID's), with the top bit clear so the serial is positive.
fn ulid_bytes() -> [u8; 16] {
    let mut bytes = ulid::Ulid::new().to_bytes();
    bytes[0] &= 0x7f;
    bytes
}

#[cfg(test)]
mod tests {
    use rcgen::{CertificateParams, KeyPair};

    use super::InstanceCa;

    #[test]
    fn signs_an_instance_csr_with_the_spiffe_san() {
        let ca = InstanceCa::new().expect("ca");
        let key = KeyPair::generate().expect("key");
        let csr = CertificateParams::new(vec!["ignored.example".to_owned()])
            .expect("params")
            .serialize_request(&key)
            .expect("csr")
            .pem()
            .expect("pem");
        let (cert, serial) = ca.sign(&csr, "0192f4a0").expect("signed");
        assert!(cert.starts_with("-----BEGIN CERTIFICATE-----"));
        assert_eq!(serial.len(), 32);
        assert!(ca.sign("not a csr", "x").is_err());
    }
}
