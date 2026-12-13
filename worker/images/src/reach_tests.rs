//! A disk is fetched from public addresses only, and an image from a public
//! address or a registry the cluster keeps a credential for: judged on each
//! address dialed, so nothing else is ever connected to.

use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, TcpListener};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::served_tests::{Layer, a_tar, served};
use super::tests::{Memory, here};
use super::*;

const REFUSED: &str = "is not a public address";

/// A server on `at` that answers every request with `head` and counts the
/// connections it was given.
fn counting(
    at: Ipv4Addr,
    head: impl Fn(u16) -> String + Send + 'static,
) -> (u16, Arc<AtomicUsize>) {
    let listener = TcpListener::bind((at, 0)).expect("a port");
    let port = listener.local_addr().expect("an address").port();
    let connected = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&connected);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            counted.fetch_add(1, Ordering::SeqCst);
            let mut request = [0u8; 4096];
            let _ = stream.read(&mut request);
            let _ = stream.write_all(head(port).as_bytes());
        }
    });
    (port, connected)
}

fn serving(body: &'static str) -> impl Fn(u16) -> String + Send + 'static {
    move |_| {
        format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
    }
}

const PUBLIC_HERE: Ipv4Addr = Ipv4Addr::new(127, 0, 0, 2);

fn public_here() -> Public {
    Public::default().treating_as_public(IpAddr::V4(PUBLIC_HERE))
}

fn refused(failed: &Result<u64, UrlError>) -> bool {
    matches!(failed, Err(UrlError::Unreadable { reason, .. }) if reason.contains(REFUSED))
}

#[test]
fn a_url_to_the_host_s_loopback_fails_and_nothing_is_connected_to() {
    let (port, connected) = counting(Ipv4Addr::LOCALHOST, serving("secret"));
    let failed = from_url(
        &format!("http://127.0.0.1:{port}/v2/_catalog"),
        &Public::default(),
        &mut Memory(Vec::new()),
    );
    assert!(refused(&failed), "{failed:?}");
    assert_eq!(connected.load(Ordering::SeqCst), 0);
}

#[test]
fn a_name_that_resolves_to_a_private_address_fails_and_nothing_is_connected_to() {
    let (port, connected) = counting(Ipv4Addr::LOCALHOST, serving("secret"));
    let failed = from_url(
        &format!("http://localhost:{port}/"),
        &Public::default(),
        &mut Memory(Vec::new()),
    );
    assert!(refused(&failed), "{failed:?}");
    assert_eq!(connected.load(Ordering::SeqCst), 0);
}

#[test]
fn a_url_to_any_address_that_is_not_public_fails_before_it_is_dialed() {
    for address in [
        "10.20.63.10:5000",
        "172.16.0.1",
        "192.168.1.1",
        "169.254.169.254",
        "100.64.0.1",
        "0.0.0.0",
        "224.0.0.1",
        "[::1]",
        "[fd00::1]",
        "[fe80::1]",
        "[::ffff:10.0.0.1]",
        "[::ffff:127.0.0.1]",
        "[::]",
    ] {
        let started = std::time::Instant::now();
        let failed = from_url(
            &format!("http://{address}/latest/meta-data/"),
            &Public::default(),
            &mut Memory(Vec::new()),
        );
        assert!(refused(&failed), "{address}: {failed:?}");
        assert!(
            started.elapsed() < std::time::Duration::from_secs(5),
            "{address} is refused before anything is dialed"
        );
    }
}

#[test]
fn a_redirect_from_a_public_address_to_a_private_one_fails_and_the_private_one_is_never_connected_to()
 {
    let (private, reached) = counting(Ipv4Addr::LOCALHOST, serving("secret"));
    let (public, asked) = counting(PUBLIC_HERE, move |_| {
        format!(
            "HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:{private}/v2/_catalog\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        )
    });
    let failed = from_url(
        &format!("http://{PUBLIC_HERE}:{public}/disk.raw"),
        &public_here(),
        &mut Memory(Vec::new()),
    );
    assert!(refused(&failed), "{failed:?}");
    assert_eq!(
        asked.load(Ordering::SeqCst),
        1,
        "the public address was asked"
    );
    assert_eq!(reached.load(Ordering::SeqCst), 0);
}

#[test]
fn a_url_at_a_public_address_is_fetched() {
    let (port, _) = counting(PUBLIC_HERE, serving("a disk"));
    let mut sink = Memory(Vec::new());
    let bytes = from_url(
        &format!("http://{PUBLIC_HERE}:{port}/disk.raw"),
        &public_here(),
        &mut sink,
    )
    .expect("the disk arrives");
    assert_eq!(bytes, 6);
    assert_eq!(sink.0, b"a disk");
}

#[test]
fn an_address_of_the_cluster_is_never_asked_even_where_it_is_public() {
    let (port, connected) = counting(PUBLIC_HERE, serving("a node"));
    let failed = from_url(
        &format!("http://{PUBLIC_HERE}:{port}/"),
        &Public::new([], [String::from("127.0.0.2:4000")])
            .treating_as_public(IpAddr::V4(PUBLIC_HERE)),
        &mut Memory(Vec::new()),
    );
    assert!(refused(&failed), "{failed:?}");
    let failed = from_url(
        &format!("http://{PUBLIC_HERE}:{port}/"),
        &Public::new([], [String::from("127.0.0.0/30")])
            .treating_as_public(IpAddr::V4(PUBLIC_HERE)),
        &mut Memory(Vec::new()),
    );
    assert!(refused(&failed), "{failed:?}");
    assert_eq!(connected.load(Ordering::SeqCst), 0);
}

#[test]
fn a_file_url_is_refused() {
    let failed = from_url("file:///etc/passwd", &here(), &mut Memory(Vec::new()));
    assert!(
        matches!(failed, Err(UrlError::Unreadable { .. })),
        "{failed:?}"
    );
}

fn an_image() -> (ImageName, ImageDigest) {
    served(
        serde_json::json!({ "config": { "Cmd": ["/hello"] } }),
        vec![Layer::tar(a_tar())],
    )
}

fn converted(
    image: &ImageName,
    digest: &ImageDigest,
    reach: &Reach,
) -> Result<Converted, ImageError> {
    convert(image, digest, None, reach, &mut Memory(Vec::new()))
}

#[test]
fn an_image_on_a_private_registry_the_cluster_keeps_no_credential_for_fails_with_why() {
    let (image, digest) = an_image();
    for reach in [
        Reach::Public(Public::default()),
        Reach::Public(Public::new([String::from("127.0.0.1:1")], [])),
    ] {
        let failed = converted(&image, &digest, &reach);
        assert!(
            matches!(&failed, Err(ImageError::NoSuchImage { reason, .. }) if reason.contains(REFUSED)),
            "{failed:?}"
        );
        let resolved = resolve(&image, None, &reach);
        assert!(
            matches!(&resolved, Err(ImageError::NoSuchImage { reason, .. }) if reason.contains(REFUSED)),
            "{resolved:?}"
        );
    }
}

#[test]
fn an_image_on_a_private_registry_the_cluster_keeps_a_credential_for_is_fetched() {
    let (image, digest) = an_image();
    let reach = super::served_tests::known(&image);
    assert_eq!(resolve(&image, None, &reach).expect("it resolves"), digest);
    let converted = converted(&image, &digest, &reach).expect("it converts");
    assert_eq!(converted.says.args, ["/hello"]);
}

#[test]
fn the_operator_s_own_images_are_fetched_wherever_they_are() {
    let (image, digest) = an_image();
    let converted = converted(&image, &digest, &Reach::Operator).expect("it converts");
    assert_eq!(converted.says.args, ["/hello"]);
}
