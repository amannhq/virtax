use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

use hickory_proto::op::{Message, Query, ResponseCode};
use hickory_proto::rr::{Name, RData, RecordType};
use tokio::net::UdpSocket;
use tokio_util::sync::CancellationToken;
use virtax_cluster::proto::{Zone, ZoneDelegated, change::Change};

use crate::api::Api;

const EVERY: Duration = Duration::from_secs(60);
const PATIENCE: Duration = Duration::from_secs(3);
const RESOLVERS: &str = "/etc/resolv.conf";

fn resolvers() -> Vec<SocketAddr> {
    std::fs::read_to_string(RESOLVERS)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| line.trim().strip_prefix("nameserver"))
        .filter_map(|address| address.trim().parse::<IpAddr>().ok())
        .map(|address| SocketAddr::new(address, 53))
        .collect()
}

fn dns_name(name: &str) -> String {
    name.trim_end_matches('.').to_lowercase()
}

async fn asked(resolver: SocketAddr, question: &[u8]) -> Option<Message> {
    let bind: SocketAddr = match resolver {
        SocketAddr::V4(_) => "0.0.0.0:0".parse().ok()?,
        SocketAddr::V6(_) => "[::]:0".parse().ok()?,
    };
    let socket = UdpSocket::bind(bind).await.ok()?;
    socket.send_to(question, resolver).await.ok()?;
    let mut buffer = vec![0; 4096];
    let (length, _) = tokio::time::timeout(PATIENCE, socket.recv_from(&mut buffer))
        .await
        .ok()?
        .ok()?;
    Message::from_vec(&buffer[..length]).ok()
}

async fn name_servers(domain: &str) -> Option<Vec<String>> {
    let mut query = Message::query();
    query.metadata.recursion_desired = true;
    query.add_query(Query::query(Name::from_ascii(domain).ok()?, RecordType::NS));
    let question = query.to_vec().ok()?;
    for resolver in resolvers() {
        let Some(answer) = asked(resolver, &question).await else {
            continue;
        };
        match answer.metadata.response_code {
            ResponseCode::NoError | ResponseCode::NXDomain => {}
            _ => continue,
        }
        return Some(
            answer
                .answers
                .iter()
                .filter_map(|record| match &record.data {
                    RData::NS(server) => Some(dns_name(&server.0.to_string())),
                    _ => None,
                })
                .collect(),
        );
    }
    None
}

fn handed(zone: &Zone, found: &[String]) -> bool {
    zone.name_servers
        .iter()
        .any(|ours| found.contains(&dns_name(ours)))
}

pub async fn watch(api: Api, stop: CancellationToken) {
    loop {
        tokio::select! {
            () = stop.cancelled() => return,
            () = tokio::time::sleep(EVERY) => {}
        }
        if !api.cluster.is_leader() {
            continue;
        }
        for zone in api.state().zones {
            let Some(found) = name_servers(&zone.domain).await else {
                continue;
            };
            let delegated = handed(&zone, &found);
            if delegated == zone.delegated {
                continue;
            }
            tracing::info!(
                zone = zone.domain,
                delegated,
                "the zone above changed its hand"
            );
            if let Err(status) = api
                .propose::<Zone>(Change::ZoneDelegated(ZoneDelegated {
                    zone: zone.id.clone(),
                    delegated,
                }))
                .await
            {
                tracing::warn!(%status, zone = zone.domain, "whether the zone is delegated is not recorded");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_zone_is_delegated_when_the_world_names_one_of_its_name_servers() {
        let zone = Zone {
            name_servers: vec![String::from("ns1.staging.virtax.dev")],
            ..Default::default()
        };
        assert!(handed(&zone, &[String::from("ns1.staging.virtax.dev")]));
        assert!(!handed(&zone, &[String::from("ns.registrar.example")]));
        assert!(!handed(&zone, &[]));
        assert!(!handed(
            &Zone::default(),
            &[String::from("ns1.staging.virtax.dev")]
        ));
    }
}
