#![allow(dead_code)]

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ed25519_dalek::{Signer, SigningKey};
use prost::Message;
use sha2::{Digest, Sha256};
use virtax_license::wire::{Payload, Signed};

pub const CONTEXT: &[u8] = b"virtax-license-v1\0";
pub const DEVELOPMENT_ID: u32 = 0xFFFF_0001;

pub fn development() -> SigningKey {
    SigningKey::from_bytes(&Sha256::digest(b"virtax-license-dev-key-v1").into())
}

pub fn payload() -> Payload {
    Payload {
        format: 1,
        id: (0..16).collect(),
        licensee: String::from("Example-Ltd"),
        issued: 1_797_206_400,
        expires: 4_102_531_199,
        cluster: None,
        grace_days: 30,
        features: vec![1],
    }
}

pub fn signature_over(payload: &[u8]) -> Vec<u8> {
    let mut message = CONTEXT.to_vec();
    message.extend_from_slice(payload);
    development().sign(&message).to_bytes().to_vec()
}

pub fn signed(payload: &Payload) -> Signed {
    let bytes = payload.encode_to_vec();
    Signed {
        key: DEVELOPMENT_ID,
        signature: signature_over(&bytes),
        payload: bytes,
    }
}

pub fn text_of(signed: &Signed) -> String {
    format!(
        "virtax-lic1_{}",
        URL_SAFE_NO_PAD.encode(signed.encode_to_vec())
    )
}

pub fn text(payload: &Payload) -> String {
    text_of(&signed(payload))
}
