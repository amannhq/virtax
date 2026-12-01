use std::net::{Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use rcgen::{BasicConstraints, CertificateParams, IsCa, Issuer, KeyPair};
use rustls::ServerConfig;
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use tokio::net::{TcpListener, TcpStream};
use tokio_rustls::TlsAcceptor;
use tokio_stream::wrappers::TcpListenerStream;
use tonic::codegen::BoxStream;
use tonic::transport::Server;
use tonic::{Code, Request, Response, Status};
use virtax_client::api::cluster::cluster_server::{Cluster, ClusterServer};
use virtax_client::api::cluster::{LeadershipAnswer, LeadershipRequest, NodesAnswer, NodesRequest};
use virtax_client::{Api, Control, OutsideApi, Unreachable, reach_outside_trusting};

#[derive(Default)]
struct Heard {
    proofs: Mutex<Vec<Option<String>>>,
    leadership: AtomicUsize,
    hang: AtomicBool,
}

impl Heard {
    fn asked(&self) -> usize {
        self.proofs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .len()
    }
}

#[derive(Clone)]
enum Cut {
    Never,
    Before(Arc<AtomicUsize>),
    OnceAsked(Arc<Heard>),
}

struct Fake(Arc<Heard>);

#[tonic::async_trait]
impl Cluster for Fake {
    async fn nodes(&self, request: Request<NodesRequest>) -> Result<Response<NodesAnswer>, Status> {
        let proof = request
            .metadata()
            .get("authorization")
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);
        self.0
            .proofs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(proof);
        if self.0.hang.load(Ordering::SeqCst) {
            std::future::pending::<()>().await;
        }
        Ok(Response::new(NodesAnswer {
            controls: vec![Control {
                name: "one".to_owned(),
                at: "10.0.0.1".to_owned(),
                ..Default::default()
            }],
            members: Vec::new(),
            leader: Some("one".to_owned()),
        }))
    }

    async fn leadership(
        &self,
        _: Request<LeadershipRequest>,
    ) -> Result<Response<BoxStream<LeadershipAnswer>>, Status> {
        self.0.leadership.fetch_add(1, Ordering::SeqCst);
        Ok(Response::new(Box::pin(tokio_stream::pending())))
    }
}

struct Authority {
    pem: String,
    issuer: Issuer<'static, KeyPair>,
}

fn authority() -> Authority {
    let key = KeyPair::generate().expect("a key");
    let mut params = CertificateParams::new(Vec::new()).expect("parameters");
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let pem = params.self_signed(&key).expect("an authority").pem();
    Authority {
        pem,
        issuer: Issuer::new(params, key),
    }
}

async fn fake(heard: &Arc<Heard>) -> SocketAddr {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .expect("a port");
    let at = listener.local_addr().expect("its address");
    tokio::spawn(
        Server::builder()
            .add_service(ClusterServer::new(Fake(Arc::clone(heard))))
            .serve_with_incoming(TcpListenerStream::new(listener)),
    );
    at
}

async fn terminator(by: &Authority, name: &str, to: SocketAddr) -> u16 {
    cutting(by, name, to, Cut::Never).await
}

async fn cutting(by: &Authority, name: &str, to: SocketAddr, cut: Cut) -> u16 {
    let key = KeyPair::generate().expect("a key");
    let leaf = CertificateParams::new(vec![name.to_owned()])
        .expect("parameters")
        .signed_by(&key, &by.issuer)
        .expect("a certificate");
    let mut config =
        ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_safe_default_protocol_versions()
            .expect("TLS versions")
            .with_no_client_auth()
            .with_single_cert(
                vec![CertificateDer::from(leaf.der().to_vec())],
                PrivateKeyDer::from_pem_slice(key.serialize_pem().as_bytes()).expect("the key"),
            )
            .expect("a server configuration");
    config.alpn_protocols = vec![b"h2".to_vec()];
    let acceptor = TlsAcceptor::from(Arc::new(config));
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .expect("a port");
    let port = listener.local_addr().expect("its address").port();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            if let Cut::Before(left) = &cut
                && left
                    .try_update(Ordering::SeqCst, Ordering::SeqCst, |left| {
                        left.checked_sub(1)
                    })
                    .is_ok()
            {
                drop(stream);
                continue;
            }
            let acceptor = acceptor.clone();
            let cut = cut.clone();
            tokio::spawn(async move {
                let Ok(mut outside) = acceptor.accept(stream).await else {
                    return;
                };
                let Ok(mut inside) = TcpStream::connect(to).await else {
                    return;
                };
                let asked = async {
                    match &cut {
                        Cut::OnceAsked(heard) => {
                            while heard.asked() == 0 {
                                tokio::time::sleep(Duration::from_millis(5)).await;
                            }
                        }
                        Cut::Never | Cut::Before(_) => std::future::pending().await,
                    }
                };
                tokio::select! {
                    _ = tokio::io::copy_bidirectional(&mut outside, &mut inside) => {}
                    () = asked => {}
                }
            });
        }
    });
    port
}

fn localhost() -> OutsideApi {
    "https://localhost".parse().expect("an outside API")
}

#[tokio::test]
async fn the_outside_is_one_endpoint_over_tls_that_carries_the_proof_and_follows_nothing() {
    let heard = Arc::new(Heard::default());
    let by = authority();
    let port = terminator(&by, "localhost", fake(&heard).await).await;
    let proof = "k-1".parse().expect("a proof");
    let mut services = reach_outside_trusting(&localhost(), port, by.pem.as_bytes(), Some(proof))
        .await
        .expect("the API to be found");
    for _ in 0..2 {
        let answer = services
            .cluster
            .nodes(NodesRequest {})
            .await
            .expect("an answer through TLS")
            .into_inner();
        assert_eq!(answer.leader.as_deref(), Some("one"));
    }
    assert_eq!(
        *heard.proofs.lock().unwrap_or_else(PoisonError::into_inner),
        vec![Some("Bearer k-1".to_owned()); 2]
    );
    assert_eq!(heard.leadership.load(Ordering::SeqCst), 0);
    assert_eq!(services.leading(), None);
    assert!(services.known().is_empty());
}

#[tokio::test]
async fn a_certificate_the_client_does_not_trust_is_refused() {
    let heard = Arc::new(Heard::default());
    let port = terminator(&authority(), "localhost", fake(&heard).await).await;
    let mut services = reach_outside_trusting(&localhost(), port, authority().pem.as_bytes(), None)
        .await
        .expect("the API to be found");
    let refused = services
        .cluster
        .nodes(NodesRequest {})
        .await
        .expect_err("no answer from an untrusted endpoint");
    assert_eq!(refused.code(), Code::Unavailable);
    assert_eq!(
        refused.message(),
        "the API at localhost shows a certificate that is not trusted here"
    );
    assert!(
        heard
            .proofs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_empty()
    );
}

#[tokio::test]
async fn a_certificate_for_another_name_is_refused() {
    let heard = Arc::new(Heard::default());
    let by = authority();
    let port = terminator(&by, "elsewhere.example", fake(&heard).await).await;
    let mut services = reach_outside_trusting(&localhost(), port, by.pem.as_bytes(), None)
        .await
        .expect("the API to be found");
    let refused = services
        .cluster
        .nodes(NodesRequest {})
        .await
        .expect_err("no answer from an endpoint with another name");
    assert_eq!(refused.code(), Code::Unavailable);
    assert_eq!(
        refused.message(),
        "the API at localhost shows a certificate for another name"
    );
    assert!(
        heard
            .proofs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_empty()
    );
}

#[tokio::test]
async fn an_outside_name_that_dns_does_not_know_is_unreachable() {
    let api: Api = "https://nowhere.invalid".parse().expect("an outside API");
    let reached = api.reach(None).await;
    assert!(matches!(
        reached,
        Err(Unreachable::Lookup { .. } | Unreachable::NoAddresses { .. })
    ));
}

#[tokio::test]
async fn a_call_that_could_not_be_sent_is_sent_again_until_the_api_answers() {
    let heard = Arc::new(Heard::default());
    let by = authority();
    let port = cutting(
        &by,
        "localhost",
        fake(&heard).await,
        Cut::Before(Arc::new(AtomicUsize::new(3))),
    )
    .await;
    let mut services = reach_outside_trusting(&localhost(), port, by.pem.as_bytes(), None)
        .await
        .expect("the API to be found");
    let mut waiting = services.waiting();
    let waited = tokio::spawn(async move {
        loop {
            if waiting.borrow_and_update().api {
                return true;
            }
            if waiting.changed().await.is_err() {
                return false;
            }
        }
    });
    let answer = services
        .cluster
        .nodes(NodesRequest {})
        .await
        .expect("an answer once the API takes the connection")
        .into_inner();
    assert_eq!(answer.leader.as_deref(), Some("one"));
    assert_eq!(heard.asked(), 1);
    assert!(waited.await.expect("the watch"));
    assert!(!services.waiting().borrow().api);
}

#[tokio::test(start_paused = true)]
async fn when_the_api_never_takes_the_call_it_says_so_in_plain_words() {
    let heard = Arc::new(Heard::default());
    let by = authority();
    let port = cutting(
        &by,
        "localhost",
        fake(&heard).await,
        Cut::Before(Arc::new(AtomicUsize::new(usize::MAX))),
    )
    .await;
    let mut services = reach_outside_trusting(&localhost(), port, by.pem.as_bytes(), None)
        .await
        .expect("the API to be found");
    let started = tokio::time::Instant::now();
    let refused = services
        .cluster
        .nodes(NodesRequest {})
        .await
        .expect_err("no answer");
    assert_eq!(refused.code(), Code::Unavailable);
    assert_eq!(refused.message(), "the API at localhost does not answer");
    assert!(started.elapsed() <= virtax_client::LEADER_WAIT);
    assert!(started.elapsed() >= Duration::from_secs(9));
    assert_eq!(heard.asked(), 0);
}

#[tokio::test]
async fn a_call_whose_connection_breaks_after_it_was_sent_is_not_made_again() {
    let heard = Arc::new(Heard::default());
    heard.hang.store(true, Ordering::SeqCst);
    let by = authority();
    let port = cutting(
        &by,
        "localhost",
        fake(&heard).await,
        Cut::OnceAsked(Arc::clone(&heard)),
    )
    .await;
    let mut services = reach_outside_trusting(&localhost(), port, by.pem.as_bytes(), None)
        .await
        .expect("the API to be found");
    let refused = services
        .cluster
        .nodes(NodesRequest {})
        .await
        .expect_err("the connection breaks");
    assert_eq!(refused.code(), Code::Unavailable);
    assert_eq!(
        refused.message(),
        "the connection to the API at localhost broke before it answered"
    );
    assert_eq!(heard.asked(), 1);
}
