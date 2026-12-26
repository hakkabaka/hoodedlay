//! OAuth 2.1 login to the PoE API: Authorization Code + PKCE, public client.
//!
//! Flow:
//! 1. Startup: load tokens from the OS keyring; refresh if the access token
//!    has expired and the refresh token is still good.
//! 2. Login: bind the loopback listener, open the browser at the authorize
//!    URL, wait for the redirect, check `state`, exchange the code, save.
//! 3. Use: [`Auth::access_token`] returns a valid token, refreshing first
//!    when needed. Refresh tokens rotate, so the new one is saved at once.
//! 4. Logout: revoke if we hold `oauth:revoke`, then delete from the keyring.
//!
//! All network work runs on background threads; the UI only reads
//! [`Auth::status`] and calls the non-blocking methods.

mod callback;
mod oauth;
mod pkce;
mod store;
mod token;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

pub use oauth::OAuthClient;
pub use token::TokenSet;

use crate::config::OAuthConfig;
use callback::CallbackServer;
use pkce::{Pkce, random_token};
pub use token::now_unix;

/// How long we wait for the user to finish logging in in the browser.
const LOGIN_TIMEOUT: Duration = Duration::from_secs(5 * 60);

#[derive(Debug, thiserror::Error)]
pub enum AuthError {
    #[error("configuration: {0}")]
    Config(String),
    #[error("couldn't listen on {addr} for the login redirect: {source}")]
    Bind {
        addr: String,
        source: std::io::Error,
    },
    #[error("login timed out")]
    Timeout,
    #[error("login cancelled")]
    Cancelled,
    #[error("authorization denied: {0}")]
    Denied(String),
    #[error("login response failed the state check")]
    StateMismatch,
    #[error("session expired or was revoked; log in again")]
    InvalidGrant,
    #[error("not logged in")]
    NotLoggedIn,
    #[error("rate limited; retry in {0}s")]
    RateLimited(u64),
    #[error("PoE server error: {0}")]
    Server(String),
    #[error("network error: {0}")]
    Http(#[from] reqwest::Error),
    #[error("secure storage error: {0}")]
    Store(#[from] keyring::Error),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("invalid data: {0}")]
    Json(#[from] serde_json::Error),
}

#[derive(Debug, Clone, PartialEq)]
pub enum AuthStatus {
    /// Reading the keyring / refreshing at startup.
    Restoring,
    LoggedOut,
    /// Browser opened; waiting for the redirect. `url` is shown in case the
    /// browser didn't open.
    WaitingForBrowser { url: String },
    /// Exchanging the code or refreshing.
    Working,
    LoggedIn {
        username: String,
        /// Unix seconds.
        access_expires_at: u64,
    },
}

#[derive(Clone)]
pub struct Auth {
    inner: Arc<Inner>,
}

struct Inner {
    client: OAuthClient,
    /// Held across a refresh so two callers can't both spend the same
    /// (rotating) refresh token.
    tokens: Mutex<Option<TokenSet>>,
    status: Mutex<AuthStatus>,
    /// Last error worth showing to the user; cleared on success.
    error: Mutex<Option<String>>,
    /// Non-fatal note, e.g. the keyring being unavailable.
    warning: Mutex<Option<String>>,
    login_running: AtomicBool,
    cancel_login: AtomicBool,
    on_change: Box<dyn Fn() + Send + Sync>,
}

impl Auth {
    /// `on_change` is called from background threads whenever the status
    /// changes (use it to request a UI repaint).
    pub fn new(
        cfg: OAuthConfig,
        on_change: impl Fn() + Send + Sync + 'static,
    ) -> Result<Self, AuthError> {
        let auth = Self {
            inner: Arc::new(Inner {
                client: OAuthClient::new(cfg)?,
                tokens: Mutex::new(None),
                status: Mutex::new(AuthStatus::Restoring),
                error: Mutex::new(None),
                warning: Mutex::new(None),
                login_running: AtomicBool::new(false),
                cancel_login: AtomicBool::new(false),
                on_change: Box::new(on_change),
            }),
        };
        let bg = auth.clone();
        std::thread::spawn(move || bg.restore());
        Ok(auth)
    }

    pub fn status(&self) -> AuthStatus {
        lock(&self.inner.status).clone()
    }

    pub fn error(&self) -> Option<String> {
        lock(&self.inner.error).clone()
    }

    pub fn warning(&self) -> Option<String> {
        lock(&self.inner.warning).clone()
    }

    pub fn http(&self) -> &reqwest::blocking::Client {
        &self.inner.client.http
    }

    /// Starts the browser login. Does nothing if one is already running.
    pub fn login(&self) {
        if self.inner.login_running.swap(true, Ordering::SeqCst) {
            return;
        }
        self.inner.cancel_login.store(false, Ordering::SeqCst);
        let bg = self.clone();
        std::thread::spawn(move || {
            let result = bg.run_login();
            bg.inner.login_running.store(false, Ordering::SeqCst);
            match result {
                Ok(()) => {}
                Err(AuthError::Cancelled) => bg.set_status(AuthStatus::LoggedOut),
                Err(e) => bg.fail(AuthStatus::LoggedOut, e),
            }
        });
    }

    pub fn cancel_login(&self) {
        self.inner.cancel_login.store(true, Ordering::SeqCst);
    }

    pub fn logout(&self) {
        let bg = self.clone();
        std::thread::spawn(move || {
            let tokens = lock(&bg.inner.tokens).take();
            if let Some(t) = tokens.filter(|t| t.has_scope("oauth:revoke")) {
                // Best effort: deleting locally is what matters.
                let _ = bg.inner.client.revoke(&t.access_token);
            }
            match store::clear() {
                Ok(()) => *lock(&bg.inner.error) = None,
                Err(e) => *lock(&bg.inner.error) = Some(e.to_string()),
            }
            bg.set_status(AuthStatus::LoggedOut);
        });
    }

    /// Returns a usable access token, refreshing it first if needed.
    /// Blocking: call from a background thread.
    pub fn access_token(&self) -> Result<String, AuthError> {
        let mut guard = lock(&self.inner.tokens);
        let now = now_unix();
        let current = guard.as_ref().ok_or(AuthError::NotLoggedIn)?;
        if current.access_valid(now) {
            return Ok(current.access_token.clone());
        }
        let refreshed = self.refresh_locked(&mut guard)?;
        Ok(refreshed.access_token.clone())
    }

    /// Call when the API answers 401: the token was revoked or expired early.
    /// Drops the access token so the next [`Auth::access_token`] refreshes.
    pub fn invalidate_access_token(&self) {
        if let Some(t) = lock(&self.inner.tokens).as_mut() {
            t.access_expires_at = 0;
        }
    }

    fn restore(&self) {
        let loaded = match store::load() {
            Ok(t) => t,
            Err(e) => {
                self.warn_store(&e);
                None
            }
        };
        let Some(tokens) = loaded else {
            return self.set_status(AuthStatus::LoggedOut);
        };
        let now = now_unix();
        let mut guard = lock(&self.inner.tokens);
        if tokens.access_valid(now) {
            let status = logged_in(&tokens);
            *guard = Some(tokens);
            drop(guard);
            return self.set_status(status);
        }
        if !tokens.can_refresh(now) {
            *guard = None;
            drop(guard);
            let _ = store::clear();
            return self.set_status(AuthStatus::LoggedOut);
        }
        *guard = Some(tokens);
        self.set_status(AuthStatus::Working);
        if let Err(e) = self.refresh_locked(&mut guard) {
            let status = match guard.as_ref() {
                // Network trouble: keep the session, the next call retries.
                Some(t) => logged_in(t),
                None => AuthStatus::LoggedOut,
            };
            drop(guard);
            self.fail(status, e);
        }
    }

    fn run_login(&self) -> Result<(), AuthError> {
        let client = &self.inner.client;
        let server = CallbackServer::bind(&client.cfg.redirect_uri)?;
        let pkce = Pkce::new();
        let state = random_token(24);
        let url = client.authorize_url(&state, &pkce.challenge).to_string();

        *lock(&self.inner.error) = None;
        self.set_status(AuthStatus::WaitingForBrowser { url: url.clone() });
        if let Err(e) = webbrowser::open(&url) {
            // Not fatal: the UI shows the URL for the user to open by hand.
            *lock(&self.inner.error) = Some(format!("couldn't open a browser: {e}"));
            (self.inner.on_change)();
        }

        let code = server.wait_for_code(&state, LOGIN_TIMEOUT, &self.inner.cancel_login)?;
        self.set_status(AuthStatus::Working);
        let resp = client.exchange_code(&code, &pkce.verifier)?;
        let tokens = TokenSet::from_response(resp, now_unix(), None);
        self.persist(&tokens);
        let status = logged_in(&tokens);
        *lock(&self.inner.tokens) = Some(tokens);
        *lock(&self.inner.error) = None;
        self.set_status(status);
        Ok(())
    }

    /// Refreshes while the caller holds the token lock.
    fn refresh_locked<'a>(
        &self,
        guard: &'a mut MutexGuard<'_, Option<TokenSet>>,
    ) -> Result<&'a TokenSet, AuthError> {
        let now = now_unix();
        let current = guard.as_ref().ok_or(AuthError::NotLoggedIn)?;
        if !current.can_refresh(now) {
            self.drop_session(guard);
            return Err(AuthError::InvalidGrant);
        }
        let refresh_token = current.refresh_token.clone().expect("checked by can_refresh");
        match self.inner.client.refresh(&refresh_token) {
            Ok(resp) => {
                let tokens = TokenSet::from_response(resp, now, guard.as_ref());
                self.persist(&tokens);
                let status = logged_in(&tokens);
                **guard = Some(tokens);
                *lock(&self.inner.error) = None;
                self.set_status(status);
                Ok(guard.as_ref().expect("just set"))
            }
            Err(AuthError::InvalidGrant) => {
                self.drop_session(guard);
                Err(AuthError::InvalidGrant)
            }
            Err(e) => Err(e),
        }
    }

    fn drop_session(&self, guard: &mut MutexGuard<'_, Option<TokenSet>>) {
        **guard = None;
        let _ = store::clear();
        *lock(&self.inner.error) = Some(AuthError::InvalidGrant.to_string());
        self.set_status(AuthStatus::LoggedOut);
    }

    /// Saves to the keyring; on failure the session stays in memory only.
    fn persist(&self, tokens: &TokenSet) {
        match store::save(tokens) {
            Ok(()) => *lock(&self.inner.warning) = None,
            Err(e) => self.warn_store(&e),
        }
    }

    fn warn_store(&self, e: &AuthError) {
        *lock(&self.inner.warning) = Some(format!(
            "{e}. The session won't be remembered after you close the app."
        ));
    }

    fn set_status(&self, status: AuthStatus) {
        *lock(&self.inner.status) = status;
        (self.inner.on_change)();
    }

    fn fail(&self, status: AuthStatus, e: AuthError) {
        *lock(&self.inner.error) = Some(e.to_string());
        self.set_status(status);
    }
}

fn logged_in(t: &TokenSet) -> AuthStatus {
    AuthStatus::LoggedIn {
        username: t.username.clone(),
        access_expires_at: t.access_expires_at,
    }
}

/// A panic on another thread must not lock the user out of the app.
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}
