//! Token persistence in the OS secure store (Secret Service on Linux,
//! Keychain on macOS, Credential Manager on Windows).
//!
//! There is deliberately no plaintext fallback: if the keyring is
//! unavailable, the session lives in memory only.

use keyring::Entry;

use super::AuthError;
use super::token::TokenSet;

const SERVICE: &str = "hoodedlay";
const ACCOUNT: &str = "poe-oauth";

fn entry() -> Result<Entry, AuthError> {
    Ok(Entry::new(SERVICE, ACCOUNT)?)
}

pub fn load() -> Result<Option<TokenSet>, AuthError> {
    match entry()?.get_password() {
        Ok(json) => match serde_json::from_str(&json) {
            Ok(tokens) => Ok(Some(tokens)),
            // Unreadable (older format, corruption): drop it and log in again.
            Err(_) => {
                clear()?;
                Ok(None)
            }
        },
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(e) => Err(e.into()),
    }
}

pub fn save(tokens: &TokenSet) -> Result<(), AuthError> {
    let json = serde_json::to_string(tokens)?;
    entry()?.set_password(&json)?;
    Ok(())
}

pub fn clear() -> Result<(), AuthError> {
    match entry()?.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(e) => Err(e.into()),
    }
}
