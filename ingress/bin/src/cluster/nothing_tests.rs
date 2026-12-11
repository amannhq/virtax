use super::*;

#[test]
fn a_host_that_points_at_nothing_is_kept_with_no_target() {
    let mut state = virtax_cluster::state::State::default();
    state
        .put::<virtax_cluster::state::Hosts>(proto::Host {
            id: "h1".to_owned(),
            hostname: "app.example.test".to_owned(),
            mode: proto::Mode::Http.into(),
            certificate: Some("c1".to_owned()),
            ..Default::default()
        })
        .unwrap();
    let view = view(&state, None);
    assert_eq!(view.hosts.len(), 1, "it keeps its name");
    assert_eq!(view.hosts[0].to, None, "and points at nothing");
}
