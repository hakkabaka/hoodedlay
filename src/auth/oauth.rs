//! HTTP calls to GGG's OAuth endpoints (blocking; never call on the UI thread).

use reqwest::StatusCode;
use reqwest::blocking::{Client, Response};
use reqwest::header::RETRY_AFTER;
use serde::Deserialize;
use url::Url;

use super::AuthError;
use super::token::TokenResponse;
use crate::config::OAuthConfig;

const AUTHORIZE_URL: &str = "https://www.pathofexile.com/oauth/authorize";
const TOKEN_URL: &str = "https://www.pathofexile.com/oauth/token";
const REVOKE_URL: &str = "https://www.pathofexile.com/oauth/token/revoke";

pub struct OAuthClient {
    pub http: Client,
    pub cfg: OAuthConfig,
}

/// RFC 6749 error body returned by the token endpoints.
#[derive(Deserialize)]
struct OAuthErrorBody {
    error: String,
    #[serde(default)]
    error_description: Option<String>,
}

impl OAuthClient {
    pub fn new(cfg: OAuthConfig) -> Result<Self, AuthError> {
        let http = Client::builder()
            .user_agent(cfg.user_agent())
            .timeout(std::time::Duration::from_secs(20))
            .build()?;
        Ok(Self { http, cfg })
    }

    pub fn authorize_url(&self, state: &str, code_challenge: &str) -> Url {
        let mut url = Url::parse(AUTHORIZE_URL).expect("static URL");
        url.query_pairs_mut()
            .append_pair("client_id", &self.cfg.client_id)
            .append_pair("response_type", "code")
            .append_pair("scope", &self.cfg.scopes.join(" "))
            .append_pair("state", state)
            .append_pair("redirect_uri", self.cfg.redirect_uri.as_str())
            .append_pair("code_challenge", code_challenge)
            .append_pair("code_challenge_method", "S256");
        url
    }

    /// Authorization codes expire after 30 seconds: call this right away.
    pub fn exchange_code(&self, code: &str, verifier: &str) -> Result<TokenResponse, AuthError> {
        let scope = self.cfg.scopes.join(" ");
        let resp = self
            .http
            .post(TOKEN_URL)
            .form(&[
                ("client_id", self.cfg.client_id.as_str()),
                ("grant_type", "authorization_code"),
                ("code", code),
                ("redirect_uri", self.cfg.redirect_uri.as_str()),
                ("scope", scope.as_str()),
                ("code_verifier", verifier),
            ])
            .send()?;
        token_response(resp)
    }

    /// The old refresh token stops working as soon as this succeeds.
    pub fn refresh(&self, refresh_token: &str) -> Result<TokenResponse, AuthError> {
        let resp = self
            .http
            .post(TOKEN_URL)
            .form(&[
                ("client_id", self.cfg.client_id.as_str()),
                ("grant_type", "refresh_token"),
                ("refresh_token", refresh_token),
            ])
            .send()?;
        token_response(resp)
    }

    /// Needs the `oauth:revoke` scope. GGG doesn't document the request
    /// format; this follows RFC 7009.
    pub fn revoke(&self, access_token: &str) -> Result<(), AuthError> {
        let resp = self
            .http
            .post(REVOKE_URL)
            .bearer_auth(access_token)
            .form(&[("token", access_token)])
            .send()?;
        if resp.status().is_success() {
            Ok(())
        } else {
            Err(oauth_error(resp))
        }
    }
}

fn token_response(resp: Response) -> Result<TokenResponse, AuthError> {
    if resp.status().is_success() {
        Ok(resp.json()?)
    } else {
        Err(oauth_error(resp))
    }
}

fn oauth_error(resp: Response) -> AuthError {
    let status = resp.status();
    if status == StatusCode::TOO_MANY_REQUESTS {
        let secs = resp
            .headers()
            .get(RETRY_AFTER)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.parse().ok())
            .unwrap_or(60);
        return AuthError::RateLimited(secs);
    }
    match resp.json::<OAuthErrorBody>() {
        Ok(body) if body.error == "invalid_grant" => AuthError::InvalidGrant,
        Ok(body) => AuthError::Server(match body.error_description {
            Some(d) => format!("{status}: {}: {d}", body.error),
            None => format!("{status}: {}", body.error),
        }),
        Err(_) => AuthError::Server(status.to_string()),
    }
}
