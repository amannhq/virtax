use super::*;
use virtax_cluster::state::{Certificates, Hosts, State, Stores, Zones};

fn kek() -> SecretKey {
    toml::Value::String("kek".to_owned()).try_into().unwrap()
}

fn host(id: &str, certificate: &str) -> proto::Host {
    proto::Host {
        id: id.to_owned(),
        hostname: format!("{id}.example.test"),
        mode: proto::Mode::Http.into(),
        certificate: Some(certificate.to_owned()),
        ..Default::default()
    }
}

fn issued(id: &str, key: &[u8]) -> proto::KeptCertificate {
    proto::KeptCertificate {
        certificate: Some(proto::Certificate {
            id: id.to_owned(),
            hostnames: vec![format!("{id}.example.test")],
            ..Default::default()
        }),
        key: kek::seal(&kek(), key).unwrap(),
        chain: "CHAIN PEM".to_owned(),
        ..Default::default()
    }
}

fn kept_in_secrets(id: &str) -> proto::KeptCertificate {
    let secret = |name: &str| virtax_machine::proto::SecretRef {
        store: "s1".to_owned(),
        name: name.to_owned(),
    };
    proto::KeptCertificate {
        certificate: Some(proto::Certificate {
            id: id.to_owned(),
            hostnames: vec![format!("{id}.example.test")],
            source: Some(proto::certificate::Source::Secrets(
                proto::certificate::FromSecrets {
                    certificate: Some(secret("tls")),
                    key: Some(secret("key")),
                },
            )),
            ..Default::default()
        }),
        ..Default::default()
    }
}

fn store(chain: &[u8]) -> proto::KeptStore {
    proto::KeptStore {
        store: Some(virtax_machine::proto::SecretStore {
            id: "s1".to_owned(),
            ..Default::default()
        }),
        sealed: [
            ("tls".to_owned(), kek::seal(&kek(), chain).unwrap()),
            ("key".to_owned(), kek::seal(&kek(), b"KEY PEM").unwrap()),
        ]
        .into_iter()
        .collect(),
        ..Default::default()
    }
}

fn first() -> State {
    let mut state = State::default();
    for (id, certificate) in [("h1", "c1"), ("h2", "c2"), ("h3", "c3")] {
        state.put::<Hosts>(host(id, certificate)).unwrap();
    }
    let Ok(_) = state.put::<Certificates>(issued("c1", b"KEY ONE"));
    let Ok(_) = state.put::<Certificates>(issued("c2", b"KEY TWO"));
    let Ok(_) = state.put::<Certificates>(kept_in_secrets("c3"));
    let Ok(_) = state.put::<Stores>(store(b"CHAIN ONE"));
    let Ok(_) = state.put::<Zones>(proto::Zone {
        id: "z1".to_owned(),
        domain: "example.test".to_owned(),
        ..Default::default()
    });
    state
}

/// A view kept across moves, which makes again only what was written since,
/// is the view made whole of each state: after a host changed, one taken
/// out, a certificate issued again, a zone changed, and a store's secret set
/// again (which a certificate kept in secrets is read from).
#[test]
fn a_view_kept_across_moves_is_the_view_made_whole_of_each_state() {
    let kek = kek();
    let mut made = Made::default();
    let mut states = vec![first()];
    let mut next = first();
    next.put::<Hosts>(host("h1", "c2")).unwrap();
    states.push(next.clone());
    next.delete::<Hosts>(&"h2".to_owned());
    states.push(next.clone());
    let Ok(_) = next.put::<Certificates>(issued("c1", b"KEY THREE"));
    states.push(next.clone());
    let Ok(_) = next.put::<Zones>(proto::Zone {
        id: "z1".to_owned(),
        domain: "example.test".to_owned(),
        name_servers: vec!["ns1.example.test".to_owned()],
        ..Default::default()
    });
    states.push(next.clone());
    let Ok(_) = next.put::<Stores>(store(b"CHAIN TWO"));
    states.push(next.clone());
    let mut before: Option<State> = None;
    for (at, state) in states.into_iter().enumerate() {
        match &before {
            Some(before) => made.forget_written(before, &state),
            None => made.clear(),
        }
        let kept = made_view(&state, Some(&kek), &mut made);
        assert_eq!(kept, view(&state, Some(&kek)), "state {at}");
        before = Some(state);
    }
}
