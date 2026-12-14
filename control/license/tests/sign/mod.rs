#![allow(dead_code)]

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ed25519_dalek::{Signer, SigningKey};
use prost::Message;
use sha2::{Digest, Sha256};

#[derive(Clone, PartialEq, prost::Message)]
pub struct Signed {
    #[prost(uint32, tag = "1")]
    pub key: u32,
    #[prost(bytes = "vec", tag = "2")]
    pub payload: Vec<u8>,
    #[prost(bytes = "vec", tag = "3")]
    pub signature: Vec<u8>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Payload {
    #[prost(uint32, tag = "1")]
    pub format: u32,
    #[prost(bytes = "vec", tag = "2")]
    pub id: Vec<u8>,
    #[prost(string, tag = "3")]
    pub licensee: String,
    #[prost(int64, tag = "4")]
    pub issued: i64,
    #[prost(int64, tag = "5")]
    pub expires: i64,
    #[prost(string, optional, tag = "6")]
    pub cluster: Option<String>,
    #[prost(uint32, tag = "7")]
    pub grace_days: u32,
    #[prost(uint32, tag = "8")]
    pub terms: u32,
    #[prost(uint32, repeated, tag = "10")]
    pub features: Vec<u32>,
}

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
        terms: 4,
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
