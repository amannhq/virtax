use super::*;

#[test]
fn only_the_hosts_end_of_the_vsock_channel_is_served() {
    assert!(served(libc::VMADDR_CID_HOST));
    assert_eq!(libc::VMADDR_CID_HOST, 2);
}

#[test]
fn a_call_from_inside_the_machine_is_not_served() {
    assert!(!served(libc::VMADDR_CID_LOCAL), "the loopback, CID 1");
    assert!(!served(3), "the machine's own CID, as the vmm gives it");
    assert!(!served(libc::VMADDR_CID_HYPERVISOR));
    assert!(!served(libc::VMADDR_CID_ANY));
    assert!(!served(42));
}

#[test]
fn a_unix_listener_is_not_taken_for_the_vsock_channel() {
    let dir = tempfile::tempdir().expect("a directory");
    let listener =
        std::os::unix::net::UnixListener::bind(dir.path().join("init")).expect("a listener");
    assert!(!on_vsock(listener.as_raw_fd()).expect("its domain"));
}

#[tokio::test]
async fn a_unix_listener_serves_every_connection_as_before() {
    use tokio_stream::StreamExt;
    let dir = tempfile::tempdir().expect("a directory");
    let path = dir.path().join("init");
    let listener = std::os::unix::net::UnixListener::bind(&path).expect("a listener");
    let mut incoming = incoming(listener.as_raw_fd()).expect("taking connections");
    let _client = std::os::unix::net::UnixStream::connect(&path).expect("a connection");
    let served = tokio::time::timeout(std::time::Duration::from_secs(5), incoming.next())
        .await
        .expect("served in time");
    assert!(matches!(served, Some(Ok(_))), "{served:?}");
}
