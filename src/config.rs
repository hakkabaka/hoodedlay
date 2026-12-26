//! Runtime configuration for talking to the PoE API.
//!
//! Nothing secret lives here: hoodedlay is a public OAuth client (PKCE, no
//! client secret). The client ID and contact still come from the environment
//! so they are not baked into the repo.

use url::Url;

use crate::auth::AuthError;

pub const DEFAULT_REDIRECT_URI: &str = "http://127.0.0.1:8080/callback";
pub const DEFAULT_SCOPES: &str = "account:profile account:characters account:leagues";

#[derive(Debug, Clone)]
pub struct OAuthConfig {
    pub client_id: String,
    /// Must match the redirect URI registered with GGG exactly.
    pub redirect_uri: Url,
    pub scopes: Vec<String>,
    /// Contact for the required User-Agent, e.g. an email or a URL.
    pub contact: String,
}

impl OAuthConfig {
    /// Reads `HOODEDLAY_CLIENT_ID`, `HOODEDLAY_CONTACT`, and optionally
    /// `HOODEDLAY_REDIRECT_URI` and `HOODEDLAY_SCOPES` (space-separated).
    pub fn from_env() -> Result<Self, AuthError> {
        let required = |key: &str| {
            std::env::var(key)
                .ok()
                .filter(|v| !v.trim().is_empty())
                .ok_or_else(|| AuthError::Config(format!("{key} is not set")))
        };
        let client_id = required("HOODEDLAY_CLIENT_ID")?;
        let contact = required("HOODEDLAY_CONTACT")?;
        let redirect = std::env::var("HOODEDLAY_REDIRECT_URI")
            .unwrap_or_else(|_| DEFAULT_REDIRECT_URI.to_owned());
        let scopes = std::env::var("HOODEDLAY_SCOPES").unwrap_or_else(|_| DEFAULT_SCOPES.to_owned());
        Self::new(client_id, &redirect, &scopes, contact)
    }

    pub fn new(
        client_id: String,
        redirect_uri: &str,
        scopes: &str,
        contact: String,
    ) -> Result<Self, AuthError> {
        let redirect_uri = Url::parse(redirect_uri)
            .map_err(|e| AuthError::Config(format!("invalid redirect URI: {e}")))?;
        validate_loopback(&redirect_uri)?;
        let scopes: Vec<String> = scopes.split_whitespace().map(str::to_owned).collect();
        if scopes.is_empty() {
            return Err(AuthError::Config("no scopes requested".into()));
        }
        Ok(Self {
            client_id,
            redirect_uri,
            scopes,
            contact,
        })
    }

    /// GGG requires `OAuth {clientId}/{version} (contact: {contact})`.
    pub fn user_agent(&self) -> String {
        format!(
            "OAuth {}/{} (contact: {})",
            self.client_id,
            env!("CARGO_PKG_VERSION"),
            self.contact
        )
    }
}

/// Public clients must redirect to a local listener we run ourselves.
fn validate_loopback(url: &Url) -> Result<(), AuthError> {
    if url.scheme() != "http" {
        return Err(AuthError::Config("redirect URI must use http://".into()));
    }
    match url.host_str() {
        Some("127.0.0.1") | Some("localhost") => {}
        _ => {
            return Err(AuthError::Config(
                "redirect URI host must be 127.0.0.1 or localhost".into(),
            ));
        }
    }
    if url.port().is_none() {
        return Err(AuthError::Config("redirect URI needs an explicit port".into()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_loopback_redirect() {
        let cfg = OAuthConfig::new("app".into(), DEFAULT_REDIRECT_URI, DEFAULT_SCOPES, "x".into())
            .unwrap();
        assert_eq!(cfg.redirect_uri.port(), Some(8080));
        assert_eq!(cfg.scopes.len(), 3);
        assert!(cfg.user_agent().starts_with("OAuth app/"));
    }

    #[test]
    fn rejects_remote_or_portless_redirect() {
        for uri in [
            "https://127.0.0.1:8080/cb",
            "http://example.com:8080/cb",
            "http://127.0.0.1/cb",
        ] {
            assert!(OAuthConfig::new("a".into(), uri, "account:profile", "x".into()).is_err());
        }
    }
}
