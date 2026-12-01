use std::time::{Duration, SystemTime};

use rcgen::{CertificateParams, Issuer, KeyPair};
use tokio_util::sync::CancellationToken;
use virtax_cluster::configuration::{self, Ca};
use virtax_cluster::proto::{
    Certificate, CertificateFailed, CertificateIssued, certificate, change::Change,
};

use crate::api::Api;

const EVERY: Duration = Duration::from_secs(5);
const DAYS: u32 = 90;

fn issued(ca: &Ca, hostnames: &[String]) -> Result<(String, String, SystemTime), rcgen::Error> {
    let signer = KeyPair::from_pem(ca.key.as_str())?;
    let authority = Issuer::from_ca_cert_pem(ca.certificate.as_str(), signer)?;
    let key = KeyPair::generate()?;
    let mut params = CertificateParams::new(hostnames.to_vec())?;
    let days = ca.days.unwrap_or(DAYS);
    let now = SystemTime::now();
    let until = now + Duration::from_secs(u64::from(days) * 86_400);
    params.not_before = now.into();
    params.not_after = until.into();
    let leaf = params.signed_by(&key, &authority)?;
    let chain = format!("{}{}", leaf.pem(), ca.certificate.as_str());
    Ok((chain, key.serialize_pem(), until))
}

pub async fn obtain(api: Api, stop: CancellationToken) {
    loop {
        tokio::select! {
            () = stop.cancelled() => return,
            () = tokio::time::sleep(EVERY) => {}
        }
        if !api.cluster.is_leader() {
            continue;
        }
        for kept in api.state().certificates {
            let Some(Certificate {
                id,
                hostnames,
                source: Some(certificate::Source::Issuer(from)),
                state,
                ..
            }) = kept.certificate
            else {
                continue;
            };
            let pending = state == certificate::State::Pending as i32 || kept.renewing;
            if !pending {
                continue;
            }
            let issuer = api
                .cluster
                .common()
                .issuers
                .iter()
                .find(|issuer| issuer.name().as_str() == from.issuer);
            let change = match issuer {
                Some(configuration::Issuer::Ca(ca)) => match issued(ca, &hostnames) {
                    Ok((chain, key, until)) => match api.seal(key.as_bytes()) {
                        Ok(sealed) => Change::CertificateIssued(CertificateIssued {
                            certificate: id.clone(),
                            chain,
                            key: sealed,
                            expires: Some(until.into()),
                        }),
                        Err(status) => Change::CertificateFailed(CertificateFailed {
                            certificate: id.clone(),
                            why: status.message().to_owned(),
                        }),
                    },
                    Err(error) => Change::CertificateFailed(CertificateFailed {
                        certificate: id.clone(),
                        why: format!("the issuer could not sign it: {error}"),
                    }),
                },
                Some(configuration::Issuer::Acme(_)) => continue,
                None => Change::CertificateFailed(CertificateFailed {
                    certificate: id.clone(),
                    why: format!("the configuration has no issuer {}", from.issuer),
                }),
            };
            if let Err(status) = api.propose::<Certificate>(change).await {
                tracing::warn!(%status, certificate = id, "what became of the certificate is not recorded");
            }
        }
    }
}
