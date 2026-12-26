use std::fmt;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

/// Refresh tokens for public clients last 7 days and are never extended:
/// a rotated refresh token inherits the expiry of the one it replaced.
pub const PUBLIC_REFRESH_LIFETIME_SECS: u64 = 7 * 24 * 60 * 60;

/// Treat tokens as expired this many seconds early, to absorb clock skew
/// and request latency.
const EXPIRY_MARGIN_SECS: u64 = 120;

/// Raw response from `/oauth/token`.
#[derive(Deserialize)]
pub struct TokenResponse {
    pub access_token: String,
    pub expires_in: u64,
    #[serde(default)]
    pub scope: String,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub sub: String,
    pub refresh_token: Option<String>,
}

/// What we keep in the OS keyring.
#[derive(Clone, Serialize, Deserialize)]
pub struct TokenSet {
    pub access_token: String,
    /// Unix seconds.
    pub access_expires_at: u64,
    pub refresh_token: Option<String>,
    /// Unix seconds.
    pub refresh_expires_at: Option<u64>,
    pub scopes: Vec<String>,
    pub username: String,
    pub sub: String,
}

impl TokenSet {
    /// Builds a token set from a token response. Pass `previous` when the
    /// response came from a refresh, so the refresh expiry carries over.
    pub fn from_response(resp: TokenResponse, now: u64, previous: Option<&TokenSet>) -> Self {
        let refresh_expires_at = resp.refresh_token.as_ref().map(|_| match previous {
            Some(prev) => prev
                .refresh_expires_at
                .unwrap_or(now + PUBLIC_REFRESH_LIFETIME_SECS),
            None => now + PUBLIC_REFRESH_LIFETIME_SECS,
        });
        let or_prev = |new: String, pick: fn(&TokenSet) -> &String| {
            if new.is_empty() {
                previous.map(|p| pick(p).clone()).unwrap_or_default()
            } else {
                new
            }
        };
        let scopes = if resp.scope.is_empty() {
            previous.map(|p| p.scopes.clone()).unwrap_or_default()
        } else {
            resp.scope.split_whitespace().map(str::to_owned).collect()
        };
        Self {
            access_token: resp.access_token,
            access_expires_at: now + resp.expires_in,
            refresh_token: resp.refresh_token,
            refresh_expires_at,
            scopes,
            username: or_prev(resp.username, |p| &p.username),
            sub: or_prev(resp.sub, |p| &p.sub),
        }
    }

    pub fn access_valid(&self, now: u64) -> bool {
        self.access_expires_at > now + EXPIRY_MARGIN_SECS
    }

    pub fn can_refresh(&self, now: u64) -> bool {
        self.refresh_token.is_some()
            && self
                .refresh_expires_at
                .is_some_and(|exp| exp > now + EXPIRY_MARGIN_SECS)
    }

    pub fn has_scope(&self, scope: &str) -> bool {
        self.scopes.iter().any(|s| s == scope)
    }
}

/// Never print tokens, even in debug output.
impl fmt::Debug for TokenSet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TokenSet")
            .field("access_token", &"<redacted>")
            .field("access_expires_at", &self.access_expires_at)
            .field("refresh_token", &self.refresh_token.as_ref().map(|_| "<redacted>"))
            .field("refresh_expires_at", &self.refresh_expires_at)
            .field("scopes", &self.scopes)
            .field("username", &self.username)
            .finish()
    }
}

pub fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resp(refresh: Option<&str>, username: &str, scope: &str) -> TokenResponse {
        TokenResponse {
            access_token: "a".into(),
            expires_in: 36_000,
            scope: scope.into(),
            username: username.into(),
            sub: "uuid".into(),
            refresh_token: refresh.map(str::to_owned),
        }
    }

    #[test]
    fn initial_login_sets_seven_day_refresh() {
        let t = TokenSet::from_response(resp(Some("r"), "exile", "account:profile"), 1000, None);
        assert_eq!(t.access_expires_at, 37_000);
        assert_eq!(t.refresh_expires_at, Some(1000 + PUBLIC_REFRESH_LIFETIME_SECS));
        assert!(t.has_scope("account:profile"));
    }

    #[test]
    fn refresh_inherits_expiry_and_identity() {
        let first = TokenSet::from_response(resp(Some("r1"), "exile", "account:profile"), 1000, None);
        let second = TokenSet::from_response(resp(Some("r2"), "", ""), 50_000, Some(&first));
        assert_eq!(second.refresh_expires_at, first.refresh_expires_at);
        assert_eq!(second.username, "exile");
        assert_eq!(second.scopes, first.scopes);
        assert_eq!(second.refresh_token.as_deref(), Some("r2"));
    }

    #[test]
    fn expiry_checks_use_margin() {
        let t = TokenSet::from_response(resp(None, "e", "s"), 0, None);
        assert!(t.access_valid(0));
        assert!(!t.access_valid(36_000 - 60));
        assert!(!t.can_refresh(0));
    }

    #[test]
    fn debug_redacts_tokens() {
        let t = TokenSet::from_response(resp(Some("secret-refresh"), "e", "s"), 0, None);
        let s = format!("{t:?}");
        assert!(!s.contains("secret-refresh"));
        assert!(s.contains("<redacted>"));
    }
}
