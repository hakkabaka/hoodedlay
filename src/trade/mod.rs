//! PoE 2 trade site client (pathofexile.com/trade2). No login needed.
//!
//! This API is GGG's trade website backend, not part of their documented
//! public API. Keep traffic to what a person clicking would cause, and obey
//! the rate limits it sends: going over locks the IP out for up to 30 min.

pub mod data;
mod limiter;
mod pseudo;
pub mod query;

use std::sync::Mutex;
use std::time::{Duration, Instant};

use reqwest::StatusCode;
use reqwest::blocking::{Client, Response};
use reqwest::header::RETRY_AFTER;
use serde::Deserialize;

use limiter::Limiter;

const BASE: &str = "https://www.pathofexile.com/api/trade2";
const WEB_BASE: &str = "https://www.pathofexile.com/trade2/search/poe2";
const REALM: &str = "poe2";
/// The fetch endpoint takes at most 10 ids per call.
pub const FETCH_PAGE: usize = 10;
/// Allow a completed search to finish fetching its listings.
const MAX_FETCH_WAIT: Duration = Duration::from_secs(3);

#[derive(Debug, thiserror::Error)]
pub enum TradeError {
    #[error("rate limited by the trade site; try again in {}s", .0.as_secs_f64().ceil().max(1.0))]
    RateLimited(Duration),
    #[error("trade site error: {0}")]
    Api(String),
    #[error("network error: {0}")]
    Http(#[from] reqwest::Error),
    #[error("unexpected response: {0}")]
    Json(#[from] serde_json::Error),
}

#[derive(Debug, Clone, Copy)]
enum Endpoint {
    Search,
    Fetch,
}

pub struct TradeClient {
    http: Client,
    search_limit: Mutex<Limiter>,
    fetch_limit: Mutex<Limiter>,
}

#[derive(Debug, Deserialize)]
pub struct SearchResult {
    pub id: String,
    pub result: Vec<String>,
    pub total: u64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Listing {
    pub listing: ListingInfo,
    pub item: ListedItem,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ListingInfo {
    pub indexed: Option<String>,
    pub price: Option<Price>,
    pub account: Option<Account>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Price {
    pub amount: f64,
    pub currency: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Account {
    pub name: String,
    /// `false` when offline, an object when online.
    pub online: Option<OnlineField>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum OnlineField {
    Offline(#[allow(dead_code)] bool),
    Online { status: Option<String> },
}

impl Account {
    /// `online`, `afk`, `offline`, …
    pub fn status(&self) -> &str {
        match &self.online {
            Some(OnlineField::Online { status }) => status.as_deref().unwrap_or("online"),
            _ => "offline",
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListedItem {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub type_line: String,
    pub ilvl: Option<u32>,
    pub stack_size: Option<u32>,
    #[serde(default)]
    pub corrupted: bool,
}

#[derive(Deserialize)]
struct FetchResponse {
    result: Vec<Option<Listing>>,
}

#[derive(Deserialize)]
struct ApiErrorBody {
    error: ApiError,
}

#[derive(Deserialize)]
struct ApiError {
    message: String,
}

impl TradeClient {
    /// `contact` goes into the User-Agent so GGG can reach the developer.
    pub fn new(contact: Option<&str>) -> Result<Self, TradeError> {
        let ua = match contact {
            Some(c) => format!("hoodedlay/{} (contact: {c})", env!("CARGO_PKG_VERSION")),
            None => format!("hoodedlay/{}", env!("CARGO_PKG_VERSION")),
        };
        Ok(Self {
            http: Client::builder()
                .user_agent(ua)
                .timeout(Duration::from_secs(20))
                .build()?,
            // Limits observed Dec 2026; replaced by the server's headers.
            search_limit: Mutex::new(Limiter::new(&[(5, 10), (15, 60), (30, 300)])),
            fetch_limit: Mutex::new(Limiter::new(&[(12, 4), (16, 12), (50, 300)])),
        })
    }

    /// `GET /data/<name>` (leagues, stats, items, static, filters).
    pub fn data(&self, name: &str) -> Result<String, TradeError> {
        let resp = self.http.get(format!("{BASE}/data/{name}")).send()?;
        Ok(check(resp)?.text()?)
    }

    pub fn search(&self, league: &str, query: &serde_json::Value) -> Result<SearchResult, TradeError> {
        let url = format!("{BASE}/search/{REALM}/{}", urlencode(league));
        let resp = self.send(Endpoint::Search, || self.http.post(&url).json(query))?;
        Ok(resp.json()?)
    }

    /// Fetches up to [`FETCH_PAGE`] listings from a search.
    pub fn fetch(&self, search: &SearchResult) -> Result<Vec<Listing>, TradeError> {
        let ids: Vec<&str> = search.result.iter().take(FETCH_PAGE).map(String::as_str).collect();
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let url = format!(
            "{BASE}/fetch/{}?query={}&realm={REALM}",
            ids.join(","),
            urlencode(&search.id)
        );
        let resp = self.send(Endpoint::Fetch, || self.http.get(&url))?;
        let body: FetchResponse = resp.json()?;
        Ok(body.result.into_iter().flatten().collect())
    }

    pub fn web_url(league: &str, search_id: &str) -> String {
        format!("{WEB_BASE}/{}/{search_id}", urlencode(league))
    }

    fn send(
        &self,
        endpoint: Endpoint,
        build: impl Fn() -> reqwest::blocking::RequestBuilder,
    ) -> Result<Response, TradeError> {
        let limiter = match endpoint {
            Endpoint::Search => &self.search_limit,
            Endpoint::Fetch => &self.fetch_limit,
        };
        // Held for the whole request, so concurrent callers queue up.
        let mut lim = limiter.lock().unwrap_or_else(|p| p.into_inner());
        let wait = lim.wait_time(Instant::now());
        if !wait.is_zero() {
            if matches!(endpoint, Endpoint::Search) || wait > MAX_FETCH_WAIT {
                return Err(TradeError::RateLimited(wait));
            }
            std::thread::sleep(wait);
        }
        lim.record(Instant::now());
        let resp = build().send()?;
        let headers = resp.headers();
        let header = |name: &str| headers.get(name).and_then(|v| v.to_str().ok());
        lim.update(header("x-rate-limit-ip"), header("x-rate-limit-ip-state"), Instant::now());
        if resp.status() == StatusCode::TOO_MANY_REQUESTS {
            let secs = header(RETRY_AFTER.as_str())
                .and_then(|v| v.parse().ok())
                .unwrap_or(60);
            let d = Duration::from_secs(secs);
            lim.block_for(d, Instant::now());
            return Err(TradeError::RateLimited(lim.wait_time(Instant::now())));
        }
        check(resp)
    }
}

fn check(resp: Response) -> Result<Response, TradeError> {
    let status = resp.status();
    if status.is_success() {
        return Ok(resp);
    }
    let message = resp
        .json::<ApiErrorBody>()
        .map(|b| b.error.message)
        .unwrap_or_else(|_| status.to_string());
    Err(TradeError::Api(message))
}

/// Percent-encodes a path segment (league names contain spaces).
fn urlencode(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes())
        .collect::<String>()
        .replace('+', "%20")
}

#[cfg(test)]
#[test]
fn short_search_cooldown_returns_without_sending() {
    let client = TradeClient::new(None).unwrap();
    client.search_limit.lock().unwrap().block_for(Duration::from_secs(2), Instant::now());
    let result = client.send(Endpoint::Search, || panic!("blocked request was built"));
    assert!(matches!(result, Err(TradeError::RateLimited(_))));
}

#[cfg(test)]
mod live_tests {
    use super::*;
    use crate::item::parse;
    use crate::trade::data::TradeData;
    use crate::trade::query::{DEFAULT_TOLERANCE, Search};

    /// Hits the real trade site: 4 data downloads, 1 search (with a pseudo
/// total and a count group), 1 fetch.
    /// Run by hand: `cargo test live -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn live_price_check() {
        let client = TradeClient::new(None).unwrap();
        let data = TradeData::load(&client, None).unwrap();
        let item = parse(
            "Item Class: Amulets\nRarity: Rare\nGrim Charm\nGold Amulet\n--------\nItem Level: 81\n--------\n\
             { Implicit Modifier }\n18(12-20)% increased Rarity of Items found\n--------\n\
             { Prefix Modifier \"Gentian\" (Tier: 6) — Mana }\n+90(90-104) to maximum Mana\n\
             { Suffix Modifier \"of the Ice\" (Tier: 2) }\n+37(36-40)% to Cold Resistance\n\
             { Suffix Modifier \"of Allaying\" (Tier: 3) }\n48(50-46)% reduced Duration of Bleeding on You\n",
        )
        .unwrap();
        let armour = parse(
            "Item Class: Body Armours\nRarity: Rare\nHate Shell\nSoldier Cuirass\n--------\nArmour: 3075 (augmented)\n--------\n\
             Item Level: 80\n--------\n54% increased Armour, Evasion and Energy Shield (rune)\n--------\n\
             103(101-110)% increased Armour\n+70(70-86) to Armour\n+256(226-256) to Armour (desecrated)\n\
             +32(31-33) to Strength\nHits against you have 44(40-50)% reduced Critical Damage Bonus\n\
             Adds 1(1-4) to 50(46-66) Lightning Damage\n",
        )
        .unwrap();
        let a = Search::from_item(&armour, &data, DEFAULT_TOLERANCE);
        for f in &a.stats {
            println!("armour: {:?} {} -> {}", f.kind, f.text, f.stat_id);
        }
        assert!(a.unmatched.is_empty(), "armour unmatched: {:?}", a.unmatched);

        let search = Search::from_item(&item, &data, DEFAULT_TOLERANCE);
        for f in search.totals.iter().chain(&search.stats) {
            println!("{:?} {:?} {} -> {} min={:?} max={:?} on={}", f.kind, f.mode, f.text, f.stat_id, f.min, f.max, f.enabled);
        }
        assert_eq!(search.stats.len(), 4, "unmatched: {:?}", search.unmatched);
        // The default market search: totals plus most of the other mods.
        assert!(search.totals.iter().any(|t| t.stat_id == "pseudo.pseudo_total_elemental_resistance" && t.enabled));
        let league = data.default_league().unwrap().to_owned();
        let found = client.search(&league, &search.to_json("any")).unwrap();
        println!("league {league}: {} results, query {}", found.total, found.id);
        let listings = client.fetch(&found).unwrap();
        for l in &listings {
            println!("{:?} {} {}", l.listing.price.as_ref().map(|p| (p.amount, &p.currency)), l.item.name, l.item.type_line);
        }
        assert!(!listings.is_empty());
    }
}
