use aes_gcm::aead::{Aead, AeadCore, KeyInit, OsRng};
use aes_gcm::{Aes256Gcm, Key, Nonce};
use sha2::{Digest, Sha256};

use crate::configuration::SecretKey;

const NONCE: usize = 12;

pub const CONSOLE_COOKIE: &str = "console cookie";

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Unopened {
    #[error("what was sealed is too short to be sealed")]
    Short,
    #[error("what was sealed was not sealed with this key, or was changed since")]
    Wrong,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("cannot seal")]
pub struct Unsealed;

pub fn derive(key: &SecretKey, purpose: &str) -> SecretKey {
    let mut derived = [0u8; 32];
    hkdf::Hkdf::<Sha256>::new(Some(b"virtax"), key.expose().as_bytes())
        .expand(purpose.as_bytes(), &mut derived)
        .expect("32 bytes is a length HKDF-SHA256 can give");
    SecretKey::made(derived.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn cipher(key: &SecretKey) -> Aes256Gcm {
    let digest = Sha256::digest(key.expose().as_bytes());
    Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(digest.as_slice()))
}

pub fn seal(key: &SecretKey, plain: &[u8]) -> Result<Vec<u8>, Unsealed> {
    let nonce = Aes256Gcm::generate_nonce(&mut OsRng);
    let sealed = cipher(key).encrypt(&nonce, plain).map_err(|_| Unsealed)?;
    let mut kept = Vec::with_capacity(NONCE + sealed.len());
    kept.extend_from_slice(nonce.as_slice());
    kept.extend_from_slice(&sealed);
    Ok(kept)
}

pub fn open(key: &SecretKey, kept: &[u8]) -> Result<Vec<u8>, Unopened> {
    let (nonce, sealed) = kept.split_at_checked(NONCE).ok_or(Unopened::Short)?;
    cipher(key)
        .decrypt(Nonce::from_slice(nonce), sealed)
        .map_err(|_| Unopened::Wrong)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(text: &str) -> SecretKey {
        toml::Value::String(text.to_owned()).try_into().unwrap()
    }

    #[test]
    fn what_is_sealed_opens_with_the_same_key_only() {
        let sealed = seal(&key("kek"), b"secret").unwrap();
        assert_eq!(open(&key("kek"), &sealed).unwrap(), b"secret");
        assert_eq!(open(&key("other"), &sealed), Err(Unopened::Wrong));
        assert_eq!(open(&key("kek"), &sealed[..4]), Err(Unopened::Short));
        assert_ne!(seal(&key("kek"), b"secret").unwrap(), sealed);
    }

    #[test]
    fn a_derived_key_is_the_same_for_the_same_kek_and_purpose_only() {
        let console = derive(&key("kek"), CONSOLE_COOKIE);
        assert_eq!(console, derive(&key("kek"), CONSOLE_COOKIE));
        assert_ne!(console, derive(&key("other"), CONSOLE_COOKIE));
        assert_ne!(console, derive(&key("kek"), "something else"));
        assert_ne!(console.expose(), "kek");
        assert_eq!(console.expose().len(), 64);
        let sealed = seal(&console, b"session").unwrap();
        assert_eq!(
            open(&derive(&key("kek"), CONSOLE_COOKIE), &sealed).unwrap(),
            b"session"
        );
        assert_eq!(open(&key("kek"), &sealed), Err(Unopened::Wrong));
    }
}
