//! Images served by a registry of the test's own on 127.0.0.1, so that an
//! image can be made as bad as a registry may serve it.

use std::io::{Read, Write};
use std::net::TcpListener;

use sha2::{Digest, Sha256};

use super::*;

/// An address of this host's own that is not loopback: where a registry the
/// cluster keeps a credential for may be, as staging's is on a node.
pub(crate) fn host_address() -> std::net::IpAddr {
    let socket = std::net::UdpSocket::bind("0.0.0.0:0").expect("a socket");
    socket.connect("192.0.2.1:9").expect("a route");
    let address = socket.local_addr().expect("an address").ip();
    assert!(!address.is_loopback(), "{address}");
    address
}

fn sha256(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let hex: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
    format!("sha256:{hex}")
}

fn architecture() -> &'static str {
    match std::env::consts::ARCH {
        "aarch64" => "arm64",
        _ => "amd64",
    }
}

/// A tar of one file, `hello`, holding `content`.
fn a_tar_of(content: &[u8]) -> Vec<u8> {
    let mut tar = tar::Builder::new(Vec::new());
    let mut header = tar::Header::new_gnu();
    header.set_size(content.len() as u64);
    header.set_mode(0o644);
    header.set_cksum();
    tar.append_data(&mut header, "hello", content)
        .expect("a file");
    tar.into_inner().expect("a tar")
}

pub(crate) fn a_tar() -> Vec<u8> {
    a_tar_of(b"hi")
}

/// One layer as the manifest names it: its bytes, their media type, and the
/// diff id the config gives it.
pub(crate) struct Layer {
    bytes: Vec<u8>,
    media_type: &'static str,
    diff_id: String,
}

impl Layer {
    pub(crate) fn tar(bytes: Vec<u8>) -> Self {
        let diff_id = sha256(&bytes);
        Self {
            bytes,
            media_type: "application/vnd.oci.image.layer.v1.tar",
            diff_id,
        }
    }
}

/// A registry on 127.0.0.1 that serves one image, `test/image`, of
/// `layers` and the config `config` (which its `rootfs` is added to): the
/// image's name and its manifest's digest.
pub(crate) fn served(config: serde_json::Value, layers: Vec<Layer>) -> (ImageName, ImageDigest) {
    let mut config = config;
    config["architecture"] = architecture().into();
    config["os"] = "linux".into();
    config["rootfs"] = serde_json::json!({
        "type": "layers",
        "diff_ids": layers.iter().map(|layer| layer.diff_id.clone()).collect::<Vec<_>>(),
    });
    let config = serde_json::to_vec(&config).expect("a config");
    let manifest = serde_json::to_vec(&serde_json::json!({
        "schemaVersion": 2,
        "mediaType": "application/vnd.oci.image.manifest.v1+json",
        "config": {
            "mediaType": "application/vnd.oci.image.config.v1+json",
            "digest": sha256(&config),
            "size": config.len(),
        },
        "layers": layers.iter().map(|layer| serde_json::json!({
            "mediaType": layer.media_type,
            "digest": sha256(&layer.bytes),
            "size": layer.bytes.len(),
        })).collect::<Vec<_>>(),
    }))
    .expect("a manifest");
    let digest = sha256(&manifest);
    let mut blobs: Vec<(String, Vec<u8>)> = vec![(sha256(&config), config)];
    blobs.extend(
        layers
            .into_iter()
            .map(|layer| (sha256(&layer.bytes), layer.bytes)),
    );
    let listener = TcpListener::bind((host_address(), 0)).expect("a port");
    let address = listener.local_addr().expect("an address");
    let served_digest = digest.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            let mut request = Vec::new();
            let mut byte = [0u8; 1];
            while !request.ends_with(b"\r\n\r\n") {
                match stream.read(&mut byte) {
                    Ok(1) => request.push(byte[0]),
                    _ => break,
                }
            }
            let request = String::from_utf8_lossy(&request);
            let mut words = request.split_whitespace();
            let (method, path) = (words.next().unwrap_or(""), words.next().unwrap_or(""));
            let (status, kind, body): (&str, &str, Vec<u8>) = if path == "/v2/" {
                ("200 OK", "application/json", b"{}".to_vec())
            } else if path.starts_with("/v2/test/image/manifests/") {
                (
                    "200 OK",
                    "application/vnd.oci.image.manifest.v1+json",
                    manifest.clone(),
                )
            } else if let Some(asked) = path.strip_prefix("/v2/test/image/blobs/") {
                match blobs.iter().find(|(digest, _)| digest == asked) {
                    Some((_, bytes)) => ("200 OK", "application/octet-stream", bytes.clone()),
                    None => ("404 Not Found", "application/json", b"{}".to_vec()),
                }
            } else {
                ("404 Not Found", "application/json", b"{}".to_vec())
            };
            let head = format!(
                "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nDocker-Content-Digest: {served_digest}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(head.as_bytes());
            if method != "HEAD" {
                let _ = stream.write_all(&body);
            }
        }
    });
    (
        ImageName::new(format!("{address}/test/image:latest")),
        ImageDigest::new(digest),
    )
}

/// The registry of `image`, served here, as one the cluster keeps a
/// credential for.
pub(crate) fn known(image: &ImageName) -> Reach {
    let (registry, _) = image.as_str().split_once('/').expect("a registry");
    Reach::Public(Public::new([registry.to_owned()], []))
}

fn a_config() -> serde_json::Value {
    serde_json::json!({ "config": { "Cmd": ["/hello"] } })
}

fn converted(image: &ImageName, digest: &ImageDigest) -> Result<Converted, ImageError> {
    let mut disk = super::tests::Memory(Vec::new());
    convert(image, digest, None, &known(image), &mut disk)
}

#[test]
fn an_image_served_whole_is_converted_with_what_it_says_to_run() {
    let (image, digest) = served(a_config(), vec![Layer::tar(a_tar())]);
    let converted = converted(&image, &digest).expect("the image converts");
    assert_eq!(converted.says.args, ["/hello"]);
}

#[test]
fn a_layer_that_claims_gzip_and_is_not_gzip_is_no_such_image_even_with_its_right_digest() {
    let mut bytes = vec![0x1f, 0x8b];
    bytes.extend(std::iter::repeat_n(0xa5, 4096));
    let layer = Layer {
        diff_id: sha256(&a_tar()),
        bytes,
        media_type: "application/vnd.oci.image.layer.v1.tar+gzip",
    };
    let (image, digest) = served(a_config(), vec![layer]);
    let failed = converted(&image, &digest);
    assert!(
        matches!(&failed, Err(ImageError::NoSuchImage { reason, .. }) if reason.contains("layer 0 is not the tar it claims to be")),
        "{failed:?}"
    );
}

#[test]
fn a_layer_that_unpacks_to_other_files_than_its_diff_id_names_is_no_such_image() {
    let mut layer = Layer::tar(a_tar());
    layer.diff_id = sha256(b"another tar");
    let (image, digest) = served(a_config(), vec![layer]);
    let failed = converted(&image, &digest);
    assert!(
        matches!(&failed, Err(ImageError::NoSuchImage { reason, .. }) if reason.contains("not to the diff id its config names")),
        "{failed:?}"
    );
}

#[test]
fn a_layer_whose_tar_stops_inside_a_file_is_no_such_image_even_with_its_right_digests() {
    let mut tar = a_tar_of(&[7; 4096]);
    tar.truncate(512 + 1000);
    let (image, digest) = served(a_config(), vec![Layer::tar(tar)]);
    let failed = converted(&image, &digest);
    assert!(
        matches!(&failed, Err(ImageError::NoSuchImage { .. })),
        "{failed:?}"
    );
}

#[test]
fn a_layer_that_claims_gzip_and_is_not_gzip_is_not_unpacked_either() {
    let mut bytes = vec![0x1f, 0x8b];
    bytes.extend(std::iter::repeat_n(0xa5, 4096));
    let layer = Layer {
        diff_id: sha256(&a_tar()),
        bytes,
        media_type: "application/vnd.oci.image.layer.v1.tar+gzip",
    };
    let (image, digest) = served(a_config(), vec![layer]);
    let directory = tempfile::tempdir().expect("a temporary directory");
    let failed = unpack(
        &image,
        &digest,
        None,
        &known(&image),
        &directory.path().join("files"),
    );
    assert!(failed.is_err(), "{failed:?}");
}

#[test]
fn an_image_s_stop_signal_comes_as_its_config_names_it_for_the_api_to_judge() {
    let config =
        |signal: &str| serde_json::json!({ "config": { "Cmd": ["/hello"], "StopSignal": signal } });
    let stops = |signal: &str| {
        let (image, digest) = served(config(signal), vec![Layer::tar(a_tar())]);
        converted(&image, &digest)
            .expect("the image converts")
            .says
            .stop_signal
    };
    assert_eq!(stops("SIGNOTAREAL").as_deref(), Some("NOTAREAL"));
    assert_eq!(stops("15").as_deref(), Some("TERM"));
}
