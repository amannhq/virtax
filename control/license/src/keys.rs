use ed25519_dalek::{Signature, VerifyingKey};

use crate::standing::{At, Licensed};
use crate::text::{self, Rejection, Taken};
use crate::{ClusterId, License};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct KeyId(pub u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Key {
    pub id: KeyId,
    pub public: [u8; 32],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Keys(&'static [Key]);

const KEY_1: Key = Key {
    id: KeyId(1),
    public: [
        0xd4, 0x5b, 0x16, 0xfe, 0xc1, 0xa2, 0x4a, 0x0d, 0x01, 0xe9, 0x07, 0xa7, 0x68, 0xcf, 0x29,
        0x76, 0xe9, 0xd3, 0xf7, 0x39, 0x1d, 0x92, 0xd8, 0xef, 0x4e, 0xb1, 0x0b, 0xc7, 0x23, 0xdf,
        0x0d, 0x03,
    ],
};

#[cfg(debug_assertions)]
pub const DEVELOPMENT: Key = Key {
    id: KeyId(0xFFFF_0001),
    public: [
        0x28, 0xb4, 0xc8, 0x38, 0x91, 0xf7, 0xd5, 0x62, 0x4e, 0xfb, 0x8e, 0x51, 0xd6, 0x9f, 0x9b,
        0x54, 0xde, 0xef, 0xbb, 0xe0, 0x0d, 0xbf, 0x49, 0xb6, 0xfc, 0x5c, 0x9a, 0x23, 0x4b, 0x0d,
        0x7a, 0xe2,
    ],
};

impl Keys {
    pub const RELEASE: Self = Self(&[KEY_1]);
    #[cfg(debug_assertions)]
    pub const DEBUG: Self = Self(&[KEY_1, DEVELOPMENT]);
    #[cfg(debug_assertions)]
    pub const BUILT: Self = Self::DEBUG;
    #[cfg(not(debug_assertions))]
    pub const BUILT: Self = Self::RELEASE;

    pub const fn keys(&self) -> &'static [Key] {
        self.0
    }

    fn find(&self, id: KeyId) -> Option<VerifyingKey> {
        let key = self.0.iter().find(|key| key.id == id)?;
        VerifyingKey::from_bytes(&key.public).ok()
    }

    pub fn read(&self, text: &str, cluster: Option<&ClusterId>) -> Result<License, Rejection> {
        self.taken(text, Taken::In(cluster))
    }

    pub fn read_for_any_cluster(&self, text: &str) -> Result<License, Rejection> {
        self.taken(text, Taken::InAnyCluster)
    }

    fn taken(&self, text: &str, taken: Taken<'_>) -> Result<License, Rejection> {
        let signed = text::signed(text)?;
        let key = self.find(KeyId(signed.key)).ok_or(Rejection::UnknownKey)?;
        let signature = Signature::from_bytes(&signed.signature);
        let mut message = Vec::with_capacity(text::CONTEXT.len() + signed.payload.len());
        message.extend_from_slice(text::CONTEXT);
        message.extend_from_slice(&signed.payload);
        key.verify_strict(&message, &signature)
            .map_err(|_| Rejection::BadSignature)?;
        text::named(&signed.payload, taken)
    }

    pub fn licensed(&self, text: Option<&str>, cluster: Option<&ClusterId>, now: At) -> Licensed {
        match text.map(|text| self.read(text, cluster)) {
            None => Licensed::None,
            Some(Err(why)) => Licensed::Rejected(why),
            Some(Ok(license)) => Licensed::at(license, now),
        }
    }
}
