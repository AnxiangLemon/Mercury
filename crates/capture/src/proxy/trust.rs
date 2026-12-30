//! Build the trust set for one upstream TLS configuration. No certificate is
//! installed. Parsing a user bundle is all-or-nothing, unlike enumerating ROOT.
use rustls::RootCertStore;
use rustls::pki_types::{CertificateDer, pem::PemObject};
use std::collections::HashSet;

const MAX_CA_PEM: usize = 128 * 1024;

fn valid_ca(der: &[u8]) -> bool {
    let Ok((rest, cert)) = x509_parser::parse_x509_certificate(der) else {
        return false;
    };
    rest.is_empty()
        && cert.is_ca()
        && cert.validity().is_valid()
        && cert
            .key_usage()
            .is_ok_and(|usage| usage.is_none_or(|u| u.value.key_cert_sign()))
        && cert
            .extended_key_usage()
            .is_ok_and(|usage| usage.is_none_or(|u| u.value.any || u.value.server_auth))
}

fn add_bundle(roots: &mut RootCertStore, pem: &str) -> Result<(), String> {
    const BEGIN: &str = "-----BEGIN CERTIFICATE-----";
    const END: &str = "-----END CERTIFICATE-----";
    if pem.len() > MAX_CA_PEM {
        return Err("附加上游 CA 合计不能超过 128 KiB".into());
    }
    // Permit whitespace between blocks, never silently persist a key, comment
    // or another PEM section skipped by a certificate-only iterator.
    let mut input = pem.trim();
    while !input.is_empty() {
        if !input.starts_with(BEGIN) {
            return Err("附加上游 CA 仅允许 PEM 公共证书，请去除私钥和其他内容".into());
        }
        let end = BEGIN.len()
            + input[BEGIN.len()..]
                .find(END)
                .ok_or("附加上游 CA 的 PEM 内容不完整")?
            + END.len();
        let (block, tail) = input.split_at(end);
        if block[BEGIN.len()..end - END.len()].contains("-----") {
            return Err("附加上游 CA 含其他 PEM 段".into());
        }
        let cert = CertificateDer::from_pem_slice(block.as_bytes())
            .map_err(|_| "无法解析附加上游 CA 的 PEM 内容")?;
        if !valid_ca(cert.as_ref()) {
            return Err("请提供有效期内、可用于签发 TLS 服务器证书的 CA 公共证书".into());
        }
        roots.add(cert).map_err(|_| "无效的附加上游 CA 证书")?;
        input = tail.trim_start();
    }
    Ok(())
}

struct SystemRoots {
    trusted: RootCertStore,
    blocked: RootCertStore,
}

impl Default for SystemRoots {
    fn default() -> Self {
        Self {
            trusted: RootCertStore::empty(),
            blocked: RootCertStore::empty(),
        }
    }
}

#[cfg(windows)]
fn system_roots() -> SystemRoots {
    use schannel::cert_context::ValidUses;
    use schannel::cert_store::CertStoreBuilder;
    const SERVER_AUTH: &str = "1.3.6.1.5.5.7.3.1";
    let mut result = SystemRoots::default();
    // The current-user ROOT view inherits the machine ROOT store. Open only
    // read-only views. A damaged or restricted entry must not break public TLS.
    let mut stores = CertStoreBuilder::new();
    stores.read_only();
    if let Ok(blocked) = stores.open_current_user("Disallowed") {
        for cert in blocked.certs() {
            let _ = result.blocked.add(CertificateDer::from(cert.to_der()));
        }
    }
    match stores.open_current_user("ROOT") {
        Ok(store) => {
            for cert in store.certs() {
                let allowed = match cert.valid_uses() {
                    Ok(ValidUses::All) => true,
                    Ok(ValidUses::Oids(oids)) => oids.iter().any(|oid| oid == SERVER_AUTH),
                    Err(_) => false,
                };
                if allowed && valid_ca(cert.to_der()) {
                    let _ = result.trusted.add(CertificateDer::from(cert.to_der()));
                }
            }
        }
        Err(err) => eprintln!("无法读取 Windows 受信任根证书，仍使用内置根和显式附加的 CA: {err}"),
    }
    result
}

#[cfg(not(windows))]
fn system_roots() -> SystemRoots {
    SystemRoots::default()
}

pub(super) fn roots(isolated: bool, pem: &str) -> Result<RootCertStore, String> {
    let system = if isolated {
        SystemRoots::default()
    } else {
        system_roots()
    };
    combine(system, pem)
}

fn combine(system: SystemRoots, pem: &str) -> Result<RootCertStore, String> {
    let mut store = RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let mut extra = RootCertStore::empty();
    add_bundle(&mut extra, pem)?;
    let blocked: HashSet<_> = system
        .blocked
        .roots
        .iter()
        .map(|a| &a.subject_public_key_info)
        .collect();
    if extra
        .roots
        .iter()
        .any(|a| blocked.contains(&a.subject_public_key_info))
    {
        return Err("附加上游 CA 已被 Windows 明确列为不受信任".into());
    }
    store.roots.extend(system.trusted.roots);
    store.roots.extend(extra.roots);
    // Keep built-in trust constraints when the platform also holds that key.
    let mut seen = HashSet::new();
    store.roots.retain(|a| {
        !blocked.contains(&a.subject_public_key_info)
            && seen.insert((a.subject.clone(), a.subject_public_key_info.clone()))
    });
    Ok(store)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ca(params: impl FnOnce(&mut rcgen::CertificateParams)) -> rcgen::Certificate {
        let mut settings = rcgen::CertificateParams::default();
        settings.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        params(&mut settings);
        settings
            .self_signed(&rcgen::KeyPair::generate().unwrap())
            .unwrap()
    }

    #[test]
    fn system_and_explicit_roots_extend_public_trust_without_overriding_distrust() {
        let local = ca(|_| {});
        let company = ca(|_| {});
        let public = roots(true, "").unwrap().len();
        assert!(public > 0);
        let mut system = SystemRoots::default();
        system.trusted.add(company.der().clone()).unwrap();
        system.trusted.add(company.der().clone()).unwrap();
        let both = combine(
            system,
            &format!("{}\n{}\n{}", local.pem(), company.pem(), local.pem()),
        )
        .unwrap();
        assert_eq!(both.len(), public + 2);
        let mut denied = SystemRoots::default();
        denied.blocked.add(company.der().clone()).unwrap();
        denied.trusted.add(company.der().clone()).unwrap();
        assert_eq!(combine(denied, "").unwrap().len(), public);
        let mut denied = SystemRoots::default();
        denied.blocked.add(company.der().clone()).unwrap();
        assert!(combine(denied, &company.pem()).is_err());
    }

    #[test]
    fn reject_ineligible_roots_and_broken_mixed_bundles() {
        let leaf = ca(|p| p.is_ca = rcgen::IsCa::NoCa);
        let expired = ca(|p| p.not_after = rcgen::date_time_ymd(2001, 1, 1));
        let client_only =
            ca(|p| p.extended_key_usages = vec![rcgen::ExtendedKeyUsagePurpose::ClientAuth]);
        let non_signer = ca(|p| p.key_usages = vec![rcgen::KeyUsagePurpose::DigitalSignature]);
        for cert in [leaf, expired, client_only, non_signer] {
            assert!(roots(true, &cert.pem()).is_err());
        }
        let good = ca(|_| {}).pem();
        assert!(roots(true, &good).is_ok());
        for suffix in [
            "not a certificate",
            "-----BEGIN CERTIFICATE-----END CERTIFICATE-----",
            "-----BEGIN CERTIFICATE-----\nYWJj\n-----END CERTIFICATE-----",
            "-----BEGIN PRIVATE KEY-----\nnot a key\n-----END PRIVATE KEY-----",
        ] {
            let err = roots(true, &format!("{good}\n{suffix}")).unwrap_err();
            assert!(!err.contains(suffix));
        }
        assert!(roots(true, &" ".repeat(MAX_CA_PEM + 1)).is_err());
    }
}
