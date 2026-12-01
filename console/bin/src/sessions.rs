use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use axum::http::header::{COOKIE, SET_COOKIE};
use axum::http::{HeaderMap, HeaderValue};

use crate::api::Token;

const COOKIE_NAME: &str = "virtax-console";
const ATTEMPT_LIFE: Duration = Duration::from_secs(15 * 60);
const ID_BYTES: usize = 32;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct BrowserId(String);

impl BrowserId {
    fn fresh() -> Self {
        let mut bytes = [0u8; ID_BYTES];
        #[expect(
            clippy::expect_used,
            reason = "a console that cannot draw random numbers cannot keep anyone's session"
        )]
        getrandom::fill(&mut bytes).expect("the system gives random bytes");
        Self(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
    }

    pub fn of(headers: &HeaderMap) -> Option<Self> {
        headers
            .get_all(COOKIE)
            .iter()
            .filter_map(|value| value.to_str().ok())
            .flat_map(|cookies| cookies.split(';'))
            .filter_map(|cookie| cookie.trim().split_once('='))
            .find(|(name, _)| *name == COOKIE_NAME)
            .map(|(_, id)| Self(id.to_owned()))
    }
}

pub struct Session {
    pub token: Token,
    pub until: SystemTime,
}

struct Attempt {
    id: String,
    started: Instant,
}

#[derive(Default)]
struct Browser {
    attempt: Option<Attempt>,
    session: Option<Session>,
}

impl Browser {
    fn kept(&self, now: SystemTime, at: Instant) -> bool {
        self.session
            .as_ref()
            .is_some_and(|session| session.until > now)
            || self
                .attempt
                .as_ref()
                .is_some_and(|attempt| at.duration_since(attempt.started) < ATTEMPT_LIFE)
    }
}

#[derive(Default)]
pub struct Sessions {
    browsers: Mutex<HashMap<BrowserId, Browser>>,
}

pub enum Cookie {
    Keep,
    Set(HeaderValue),
}

impl Cookie {
    pub fn headers(self) -> HeaderMap {
        let mut headers = HeaderMap::new();
        if let Self::Set(value) = self {
            headers.insert(SET_COOKIE, value);
        }
        headers
    }
}

impl Sessions {
    fn browsers(&self) -> MutexGuard<'_, HashMap<BrowserId, Browser>> {
        self.browsers.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn token(&self, browser: Option<&BrowserId>) -> Option<Token> {
        let browser = browser?;
        let mut browsers = self.browsers();
        let held = browsers.get_mut(browser)?;
        match &held.session {
            Some(session) if session.until > SystemTime::now() => Some(session.token.clone()),
            Some(_) => {
                held.session = None;
                None
            }
            None => None,
        }
    }

    pub fn attempting(&self, browser: Option<BrowserId>, attempt: String) -> Cookie {
        let now = SystemTime::now();
        let at = Instant::now();
        let mut browsers = self.browsers();
        browsers.retain(|_, browser| browser.kept(now, at));
        let (browser, cookie) = match browser.filter(|browser| browsers.contains_key(browser)) {
            Some(browser) => (browser, Cookie::Keep),
            None => {
                let browser = BrowserId::fresh();
                let cookie = Cookie::Set(cookie(&browser, None));
                (browser, cookie)
            }
        };
        browsers.entry(browser).or_default().attempt = Some(Attempt {
            id: attempt,
            started: at,
        });
        cookie
    }

    pub fn attempt(&self, browser: Option<&BrowserId>) -> Option<String> {
        let browsers = self.browsers();
        browsers
            .get(browser?)?
            .attempt
            .as_ref()
            .filter(|attempt| attempt.started.elapsed() < ATTEMPT_LIFE)
            .map(|attempt| attempt.id.clone())
    }

    pub fn signed_in(&self, browser: &BrowserId, session: Session) -> Cookie {
        let renewed = BrowserId::fresh();
        let lasts = session
            .until
            .duration_since(SystemTime::now())
            .unwrap_or_default();
        let mut browsers = self.browsers();
        browsers.remove(browser);
        browsers.insert(
            renewed.clone(),
            Browser {
                attempt: None,
                session: Some(session),
            },
        );
        Cookie::Set(cookie(&renewed, Some(lasts)))
    }

    pub fn forget(&self, browser: &BrowserId) -> Cookie {
        self.browsers().remove(browser);
        Cookie::Set(HeaderValue::from_static(
            "virtax-console=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0",
        ))
    }
}

fn cookie(browser: &BrowserId, lasts: Option<Duration>) -> HeaderValue {
    let mut cookie = format!(
        "{COOKIE_NAME}={}; Path=/; HttpOnly; SameSite=Lax",
        browser.0
    );
    if let Some(lasts) = lasts {
        cookie.push_str(&format!("; Max-Age={}", lasts.as_secs()));
    }
    #[expect(
        clippy::expect_used,
        reason = "the cookie is made of a fixed name, hex digits and digits"
    )]
    HeaderValue::try_from(cookie).expect("a cookie is a header value")
}
