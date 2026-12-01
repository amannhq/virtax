use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rcgen::{CertificateParams, Issuer, KeyPair};
use tokio_util::sync::CancellationToken;
use virtax_cluster::configuration::{self, Ca};
use virtax_cluster::proto::{
    Certificate, CertificateFailed, CertificateIssued, KeptCertificate, certificate, change::Change,
};
use x509_parser::pem::parse_x509_pem;

use crate::acme;
use crate::api::Api;

const EVERY: Duration = Duration::from_secs(5);
const DAYS: u32 = 90;
const SOON: i64 = 30 * 86_400;
const AGAIN: Duration = Duration::from_secs(3600);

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

fn validity(chain: &str) -> Option<(i64, i64)> {
    let (_, pem) = parse_x509_pem(chain.as_bytes()).ok()?;
    let leaf = pem.parse_x509().ok()?;
    let validity = leaf.validity();
    Some((
        validity.not_before.timestamp(),
        validity.not_after.timestamp(),
    ))
}

fn seconds(time: SystemTime) -> i64 {
    time.duration_since(UNIX_EPOCH).map_or(0, |since| {
        i64::try_from(since.as_secs()).unwrap_or(i64::MAX)
    })
}

fn running_out(kept: &KeptCertificate, now: SystemTime) -> bool {
    let Some(certificate) = &kept.certificate else {
        return false;
    };
    if certificate.state() != certificate::State::Issued {
        return false;
    }
    let Some((from, until)) = validity(&kept.chain).or_else(|| {
        let until = certificate.expires.as_ref()?.seconds;
        Some((until - SOON, until))
    }) else {
        return false;
    };
    let soon = ((until - from) / 3).min(SOON);
    until - seconds(now) < soon
}

fn issued_change(api: &Api, id: &str, chain: String, key: &str) -> Change {
    let expires = validity(&chain).map(|(_, until)| prost_types::Timestamp {
        seconds: until,
        nanos: 0,
    });
    match api.seal(key.as_bytes()) {
        Ok(sealed) => Change::CertificateIssued(CertificateIssued {
            certificate: id.to_owned(),
            chain,
            key: sealed,
            expires,
        }),
        Err(status) => Change::CertificateFailed(CertificateFailed {
            certificate: id.to_owned(),
            why: status.message().to_owned(),
        }),
    }
}

async fn record(api: &Api, id: &str, change: Change) {
    if let Err(status) = api.propose::<Certificate>(change).await {
        tracing::warn!(%status, certificate = id, "what became of the certificate is not recorded");
    }
}

#[derive(Default)]
struct Asking {
    busy: HashSet<String>,
    renewed: HashMap<String, Instant>,
}

pub async fn obtain(api: Api, stop: CancellationToken) {
    let asking = Arc::new(Mutex::new(Asking::default()));
    loop {
        tokio::select! {
            () = stop.cancelled() => return,
            () = tokio::time::sleep(EVERY) => {}
        }
        if !api.cluster.is_leader() {
            continue;
        }
        let now = SystemTime::now();
        for kept in api.state().certificates {
            let running_out = running_out(&kept, now);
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
            let asked = state == certificate::State::Pending as i32 || kept.renewing;
            if !asked && !running_out {
                continue;
            }
            let issuer = api
                .cluster
                .common()
                .issuers
                .iter()
                .find(|issuer| issuer.name().as_str() == from.issuer)
                .cloned();
            let change = match issuer {
                Some(configuration::Issuer::Ca(ca)) => match issued(&ca, &hostnames) {
                    Ok((chain, key, _)) => issued_change(&api, &id, chain, &key),
                    Err(error) => Change::CertificateFailed(CertificateFailed {
                        certificate: id.clone(),
                        why: format!("the issuer could not sign it: {error}"),
                    }),
                },
                Some(configuration::Issuer::Acme(acme)) => {
                    {
                        let mut asking = asking
                            .lock()
                            .expect("the certificates asked for are not poisoned");
                        let lately = asking
                            .renewed
                            .get(&id)
                            .is_some_and(|at| at.elapsed() < AGAIN);
                        if asking.busy.contains(&id) || (!asked && lately) {
                            continue;
                        }
                        asking.busy.insert(id.clone());
                        asking.renewed.insert(id.clone(), Instant::now());
                    }
                    let (api, asking) = (api.clone(), asking.clone());
                    tokio::spawn(async move {
                        tracing::info!(
                            certificate = id,
                            issuer = acme.name.as_str(),
                            "asking the ACME authority for a certificate"
                        );
                        let change = match acme::obtain(&api, &acme, &id, &hostnames).await {
                            Ok(got) => issued_change(&api, &id, got.chain, &got.key),
                            Err(why) => {
                                tracing::warn!(certificate = id, %why, "the ACME authority gave no certificate");
                                Change::CertificateFailed(CertificateFailed {
                                    certificate: id.clone(),
                                    why,
                                })
                            }
                        };
                        record(&api, &id, change).await;
                        asking
                            .lock()
                            .expect("the certificates asked for are not poisoned")
                            .busy
                            .remove(&id);
                    });
                    continue;
                }
                None => Change::CertificateFailed(CertificateFailed {
                    certificate: id.clone(),
                    why: format!("the configuration has no issuer {}", from.issuer),
                }),
            };
            record(&api, &id, change).await;
        }
    }
}
