use super::*;

fn sleeping(at: Ipv4Addr, phase: &str) -> String {
    format!(
        r#"
        [[machines]]
        id = "sleeping"
        address = "{at}"
        on = "worker-0"
        phase = "{phase}"
        "#
    )
}

fn waking_state(at: Ipv4Addr, made: &Made, mode: Mode, port: u16, phase: &str) -> String {
    [
        sleeping(at, phase),
        host(
            "w",
            "a.example.test",
            mode,
            "sleeping",
            port,
            "wakes = true",
        ),
        certificate_entry(made),
    ]
    .concat()
}

/// An http request for a host that wakes, while its machine is hibernated,
/// is held, and goes on to the machine the moment the cluster's state has
/// it running.
#[tokio::test]
async fn an_http_request_for_a_host_that_wakes_is_held_until_its_machine_runs() {
    let at = address(61);
    let made = certificate(&["*.example.test", "a.example.test"]);
    let echo = echo_http(at, "woken").await;
    let ingress =
        Ingress::start(at, &waking_state(at, &made, Mode::Http, echo, "hibernated")).await;
    let mut send = http(tls(at, "a.example.test", &[b"http/1.1"]).await.unwrap()).await;
    let asked = tokio::spawn(async move { get(&mut send, "a.example.test", "/held").await });
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(
        !asked.is_finished(),
        "the request is held while the machine wakes"
    );
    ingress.change(&waking_state(at, &made, Mode::Http, echo, "running"));
    let (status, body) = tokio::time::timeout(PATIENCE, asked)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(status, StatusCode::OK);
    assert!(body.starts_with("woken\n/held\n"), "{body}");
    ingress.stop().await;
}

/// A connection for a pass host that wakes is held, and its bytes go on to
/// the machine once it runs.
#[tokio::test]
async fn a_pass_connection_for_a_host_that_wakes_is_held_until_its_machine_runs() {
    let at = address(62);
    let made = certificate(&["a.example.test"]);
    let echo = echo_tls(at, &made).await;
    let ingress =
        Ingress::start(at, &waking_state(at, &made, Mode::Pass, echo, "hibernated")).await;
    let connecting = tokio::spawn(async move { tls(at, "a.example.test", &[]).await });
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(
        !connecting.is_finished(),
        "the connection is held while the machine wakes"
    );
    ingress.change(&waking_state(at, &made, Mode::Pass, echo, "running"));
    let stream = tokio::time::timeout(PATIENCE, connecting)
        .await
        .unwrap()
        .unwrap()
        .expect("the machine answers the held connection");
    assert_eq!(shown(&stream), made.der, "the machine's own certificate");
    ingress.stop().await;
}

/// A machine that does not run within ten seconds is answered as one that
/// does not answer: 502 for an http host.
#[tokio::test]
async fn a_machine_that_does_not_wake_within_ten_seconds_is_answered_502() {
    let at = address(63);
    let made = certificate(&["*.example.test", "a.example.test"]);
    let ingress =
        Ingress::start(at, &waking_state(at, &made, Mode::Http, 8080, "hibernated")).await;
    let mut send = http(tls(at, "a.example.test", &[b"http/1.1"]).await.unwrap()).await;
    let started = Instant::now();
    let (status, _) = get(&mut send, "a.example.test", "/").await;
    assert_eq!(status, StatusCode::BAD_GATEWAY);
    let waited = started.elapsed();
    assert!(
        waited >= Duration::from_secs(10) && waited < Duration::from_secs(15),
        "{waited:?}"
    );
    ingress.stop().await;
}

/// Only a hibernated machine is woken: a stopped one, and a hibernated one
/// behind a host that does not wake, are answered at once.
#[tokio::test]
async fn a_stopped_machine_or_a_host_that_does_not_wake_is_answered_at_once() {
    let at = address(64);
    let made = certificate(&["*.example.test", "a.example.test"]);
    let state = [
        sleeping(at, "hibernated"),
        host(
            "s",
            "a.example.test",
            Mode::Http,
            "stopped",
            8080,
            "wakes = true",
        ),
        host("n", "b.example.test", Mode::Http, "sleeping", 8080, ""),
        certificate_entry(&made),
    ]
    .concat();
    let ingress = Ingress::start(at, &state).await;
    for name in ["a.example.test", "b.example.test"] {
        let mut send = http(tls(at, name, &[b"http/1.1"]).await.unwrap()).await;
        let started = Instant::now();
        let (status, _) = get(&mut send, name, "/").await;
        assert_eq!(status, StatusCode::BAD_GATEWAY, "{name}");
        assert!(started.elapsed() < Duration::from_secs(2), "{name} at once");
    }
    ingress.stop().await;
}
