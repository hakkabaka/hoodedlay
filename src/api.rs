//! PoE API calls. Blocking: run them off the UI thread.

use reqwest::StatusCode;
use reqwest::blocking::Response;
use reqwest::header::RETRY_AFTER;
use serde::Deserialize;
use serde::de::DeserializeOwned;

use crate::auth::{Auth, AuthError};

const API_BASE: &str = "https://api.pathofexile.com";

#[derive(Debug, Clone, Deserialize)]
pub struct Profile {
    pub uuid: String,
    pub name: String,
}

/// `GET /profile` (scope `account:profile`).
pub fn profile(auth: &Auth) -> Result<Profile, AuthError> {
    get(auth, "/profile")
}

/// GET with a bearer token. On 401 the token is refreshed once and the
/// request retried; a second 401 means the session is gone.
fn get<T: DeserializeOwned>(auth: &Auth, path: &str) -> Result<T, AuthError> {
    let url = format!("{API_BASE}{path}");
    let send = |token: &str| auth.http().get(&url).bearer_auth(token).send();

    let mut resp = send(&auth.access_token()?)?;
    if resp.status() == StatusCode::UNAUTHORIZED {
        auth.invalidate_access_token();
        resp = send(&auth.access_token()?)?;
    }
    parse(resp)
}

fn parse<T: DeserializeOwned>(resp: Response) -> Result<T, AuthError> {
    let status = resp.status();
    if status.is_success() {
        return Ok(resp.json()?);
    }
    Err(match status {
        StatusCode::TOO_MANY_REQUESTS => AuthError::RateLimited(
            resp.headers()
                .get(RETRY_AFTER)
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.parse().ok())
                .unwrap_or(60),
        ),
        StatusCode::UNAUTHORIZED => AuthError::InvalidGrant,
        StatusCode::FORBIDDEN => AuthError::Server("403: token lacks the scope for this call".into()),
        _ => AuthError::Server(status.to_string()),
    })
}
