use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use axum::http::header::{COOKIE, SET_COOKIE};
use axum::http::{HeaderMap, HeaderValue};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use virtax_cluster::configuration::SecretKey;
use virtax_cluster::kek;

use crate::api::Token;
use crate::failure::{Class, Failure};
use crate::outside::Scheme;

const SESSION: &str = "virtax-console";
const ATTEMPT: &str = "virtax-console-attempt";
const ATTEMPT_LIFE: Duration = Duration::from_secs(15 * 60);
const ID_BYTES: usize = 32;

/// Where random bytes come from: the system's, but for tests.
type Fill = fn(&mut [u8]) -> Result<(), getrandom::Error>;

fn random<const N: usize>(fill: Fill) -> Result<[u8; N], getrandom::Error> {
    let mut bytes = [0u8; N];
    fill(&mut bytes)?;
    Ok(bytes)
}

fn no_random_bytes(error: getrandom::Error) -> Failure {
    Failure::new(
        Class::Unavailable,
        format!("this console cannot get random bytes from the system: {error}"),
    )
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub fn fresh_key() -> SecretKey {
    #[expect(
        clippy::expect_used,
        reason = "the key is made at start, and a weak key is worse than no start"
    )]
    let bytes = random::<32>(getrandom::fill).expect(
        "a console that cannot draw random numbers cannot make the key it keeps sign-ins with",
    );
    #[expect(
        clippy::expect_used,
        reason = "a key deserializes from any text, and hex digits are text"
    )]
    serde_json::from_value(Value::String(hex(&bytes))).expect("a key is made of text")
}

fn cookie<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers
        .get_all(COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|cookies| cookies.split(';'))
        .filter_map(|cookie| cookie.trim().split_once('='))
        .find(|(named, _)| *named == name)
        .map(|(_, value)| value)
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct BrowserId(String);

impl BrowserId {
    fn fresh(fill: Fill) -> Result<Self, Failure> {
        Ok(Self(hex(
            &random::<ID_BYTES>(fill).map_err(no_random_bytes)?
        )))
    }

    fn of(headers: &HeaderMap) -> Option<Self> {
        cookie(headers, ATTEMPT).map(|id| Self(id.to_owned()))
    }
}

#[derive(Serialize, Deserialize)]
pub struct Session {
    token: String,
    until: u64,
    person: Value,
}

impl Session {
    pub fn new(token: String, until: SystemTime, person: Value) -> Self {
        Self {
            token,
            until: until
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs(),
            person,
        }
    }

    fn lasts(&self) -> Duration {
        (SystemTime::UNIX_EPOCH + Duration::from_secs(self.until))
            .duration_since(SystemTime::now())
            .unwrap_or_default()
    }
}

struct Attempt {
    id: String,
    started: Instant,
}

pub struct Sessions {
    key: SecretKey,
    attempts: Mutex<HashMap<BrowserId, Attempt>>,
    fill: Fill,
}

#[derive(Default)]
pub struct Cookies(Vec<HeaderValue>);

impl Cookies {
    pub fn headers(self) -> HeaderMap {
        let mut headers = HeaderMap::new();
        for value in self.0 {
            headers.append(SET_COOKIE, value);
        }
        headers
    }
}

fn set(name: &str, value: &str, lasts: Duration, scheme: Scheme) -> HeaderValue {
    let mut cookie = format!(
        "{name}={value}; Path=/; HttpOnly; SameSite=Lax; Max-Age={}",
        lasts.as_secs()
    );
    if scheme == Scheme::Https {
        cookie.push_str("; Secure");
    }
    #[expect(
        clippy::expect_used,
        reason = "a cookie is made of a fixed name, hex digits, base64url and digits"
    )]
    HeaderValue::try_from(cookie).expect("a cookie is a header value")
}

impl Sessions {
    pub fn new(key: SecretKey) -> Self {
        Self {
            key,
            attempts: Mutex::default(),
            fill: getrandom::fill,
        }
    }

    fn attempts(&self) -> MutexGuard<'_, HashMap<BrowserId, Attempt>> {
        self.attempts.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn carried(headers: &HeaderMap) -> bool {
        cookie(headers, SESSION).is_some_and(|value| !value.is_empty())
    }

    pub fn token(&self, headers: &HeaderMap) -> Option<Token> {
        let sealed = URL_SAFE_NO_PAD.decode(cookie(headers, SESSION)?).ok()?;
        let plain = kek::open(&self.key, &sealed).ok()?;
        let session: Session = serde_json::from_slice(&plain).ok()?;
        (session.lasts() > Duration::ZERO).then(|| Token::new(session.token))
    }

    /// A new sign-in attempt for this browser, or Unavailable when the
    /// system gives no random bytes to name it with: an attempt is never named
    /// by anything a caller could guess.
    pub fn attempting(
        &self,
        headers: &HeaderMap,
        attempt: String,
        scheme: Scheme,
    ) -> Result<Cookies, Failure> {
        let browser = BrowserId::fresh(self.fill)?;
        let at = Instant::now();
        let mut attempts = self.attempts();
        attempts.retain(|_, attempt| at.duration_since(attempt.started) < ATTEMPT_LIFE);
        if let Some(earlier) = BrowserId::of(headers) {
            attempts.remove(&earlier);
        }
        let cookie = set(ATTEMPT, &browser.0, ATTEMPT_LIFE, scheme);
        attempts.insert(
            browser,
            Attempt {
                id: attempt,
                started: at,
            },
        );
        Ok(Cookies(vec![cookie]))
    }

    pub fn attempt(&self, headers: &HeaderMap) -> Option<(BrowserId, String)> {
        let browser = BrowserId::of(headers)?;
        let id = self
            .attempts()
            .get(&browser)
            .filter(|attempt| attempt.started.elapsed() < ATTEMPT_LIFE)
            .map(|attempt| attempt.id.clone())?;
        Some((browser, id))
    }

    pub fn signed_in(
        &self,
        browser: &BrowserId,
        session: &Session,
        scheme: Scheme,
    ) -> Result<Cookies, kek::Unsealed> {
        let plain = serde_json::to_vec(session).map_err(|_| kek::Unsealed)?;
        let sealed = URL_SAFE_NO_PAD.encode(kek::seal(&self.key, &plain)?);
        self.attempts().remove(browser);
        Ok(Cookies(vec![
            set(SESSION, &sealed, session.lasts(), scheme),
            set(ATTEMPT, "", Duration::ZERO, scheme),
        ]))
    }

    pub fn forget(scheme: Scheme) -> Cookies {
        Cookies(vec![set(SESSION, "", Duration::ZERO, scheme)])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sign_in_begun_when_the_system_gives_no_random_bytes_is_unavailable_and_kept_nowhere() {
        let mut sessions = Sessions::new(fresh_key());
        sessions.fill = |_| Err(getrandom::Error::UNSUPPORTED);
        let refused = sessions
            .attempting(&HeaderMap::new(), "a-1".to_owned(), Scheme::Https)
            .err()
            .expect("no attempt without random bytes");
        assert_eq!(refused.class, Class::Unavailable);
        assert!(sessions.attempts().is_empty());
    }

    fn texts(cookies: &Cookies) -> Vec<String> {
        cookies
            .0
            .iter()
            .filter_map(|value| value.to_str().ok())
            .map(str::to_owned)
            .collect()
    }

    fn sent(cookies: &Cookies, name: &str) -> HeaderMap {
        texts(cookies)
            .iter()
            .filter_map(|cookie| cookie.split(';').next())
            .filter(|pair| pair.starts_with(&format!("{name}=")))
            .filter_map(|pair| HeaderValue::from_str(pair).ok())
            .map(|value| (COOKIE, value))
            .collect()
    }

    fn signed(sessions: &Sessions, until: SystemTime, scheme: Scheme) -> Cookies {
        let attempt = sessions
            .attempting(&HeaderMap::new(), "a-1".to_owned(), scheme)
            .expect("the system gives random bytes");
        let (browser, id) = sessions
            .attempt(&sent(&attempt, ATTEMPT))
            .expect("the attempt is kept");
        assert_eq!(id, "a-1");
        let session = Session::new(
            "tok-1".to_owned(),
            until,
            serde_json::json!({ "id": "p-1" }),
        );
        let cookies = sessions
            .signed_in(&browser, &session, scheme)
            .expect("a session seals");
        assert_eq!(sessions.attempt(&sent(&attempt, ATTEMPT)), None);
        cookies
    }

    #[test]
    fn a_session_sealed_at_one_console_is_known_at_another_of_the_same_cluster() {
        let kek = fresh_key();
        let one = Sessions::new(kek::derive(&kek, kek::CONSOLE_COOKIE));
        let cookies = signed(
            &one,
            SystemTime::now() + Duration::from_secs(3600),
            Scheme::Https,
        );
        let browser = sent(&cookies, SESSION);
        let other = Sessions::new(kek::derive(&kek, kek::CONSOLE_COOKIE));
        assert_eq!(other.token(&browser), Some(Token::new("tok-1".to_owned())));
        let elsewhere = Sessions::new(kek::derive(&fresh_key(), kek::CONSOLE_COOKIE));
        assert_eq!(elsewhere.token(&browser), None);
        let all = texts(&cookies);
        assert!(all[0].starts_with("virtax-console="), "{all:?}");
        assert!(
            all[0].contains("; HttpOnly; SameSite=Lax; Max-Age=3"),
            "{all:?}"
        );
        assert!(all[0].ends_with("; Secure"), "{all:?}");
        assert!(!all[0].contains("tok-1"), "{all:?}");
        assert_eq!(
            all[1],
            "virtax-console-attempt=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0; Secure"
        );
    }

    #[test]
    fn a_changed_or_ended_session_is_no_session() {
        let sessions = Sessions::new(fresh_key());
        let cookies = signed(
            &sessions,
            SystemTime::now() + Duration::from_secs(3600),
            Scheme::Http,
        );
        assert!(!texts(&cookies)[0].contains("Secure"));
        let pair = texts(&cookies)[0]
            .split(';')
            .next()
            .unwrap_or_default()
            .to_owned();
        let flipped = if pair.ends_with('A') { 'B' } else { 'A' };
        let changed = format!("{}{flipped}", &pair[..pair.len() - 1]);
        let headers: HeaderMap = HeaderValue::from_str(&changed)
            .into_iter()
            .map(|value| (COOKIE, value))
            .collect();
        assert!(Sessions::carried(&headers));
        assert_eq!(sessions.token(&headers), None);
        let ended = signed(
            &sessions,
            SystemTime::now() - Duration::from_secs(1),
            Scheme::Http,
        );
        assert_eq!(sessions.token(&sent(&ended, SESSION)), None);
        assert_eq!(
            texts(&Sessions::forget(Scheme::Https)),
            vec!["virtax-console=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0; Secure".to_owned()]
        );
    }
}
