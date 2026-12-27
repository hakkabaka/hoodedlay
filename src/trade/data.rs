//! Static trade data (leagues, stats, item bases, currency names), fetched
//! from the trade site and cached on disk for a day.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde::Deserialize;

use super::{TradeClient, TradeError};

const MAX_AGE: Duration = Duration::from_secs(24 * 60 * 60);

#[derive(Debug, Clone, PartialEq)]
pub struct StatRef {
    pub group: String,
    pub id: String,
}

#[derive(Debug, Default)]
pub struct TradeData {
    pub leagues: Vec<String>,
    /// Stat template text (`# to Strength`) → stats with that text.
    pub stats: HashMap<String, Vec<StatRef>>,
    /// Non-unique base types, for finding the base in a magic item's name.
    pub bases: Vec<String>,
    /// Currency id (`exalted`) → display name (`Exalted Orb`).
    pub currency_names: HashMap<String, String>,
}

#[derive(Deserialize)]
struct Envelope<T> {
    result: Vec<T>,
}

#[derive(Deserialize)]
struct League {
    id: String,
    realm: Option<String>,
}

#[derive(Deserialize)]
struct Group<E> {
    id: String,
    entries: Vec<E>,
}

#[derive(Deserialize)]
struct StatEntry {
    id: String,
    text: String,
}

#[derive(Deserialize)]
struct ItemEntry {
    #[serde(rename = "type")]
    type_: String,
    name: Option<String>,
}

#[derive(Deserialize)]
struct StaticEntry {
    id: String,
    text: String,
}

impl TradeData {
    pub fn load(client: &TradeClient, cache_dir: Option<&Path>) -> Result<Self, TradeError> {
        let get = |name: &str| cached(client, cache_dir, name);
        Self::from_json(&get("leagues")?, &get("stats")?, &get("items")?, &get("static")?)
    }

    pub fn from_json(leagues: &str, stats: &str, items: &str, statics: &str) -> Result<Self, TradeError> {
        let leagues: Envelope<League> = serde_json::from_str(leagues)?;
        let stats: Envelope<Group<StatEntry>> = serde_json::from_str(stats)?;
        let items: Envelope<Group<ItemEntry>> = serde_json::from_str(items)?;
        let statics: Envelope<Group<StaticEntry>> = serde_json::from_str(statics)?;

        let mut stat_map: HashMap<String, Vec<StatRef>> = HashMap::new();
        for group in stats.result {
            for e in group.entries {
                stat_map.entry(e.text).or_default().push(StatRef {
                    group: group.id.clone(),
                    id: e.id,
                });
            }
        }
        let mut bases: Vec<String> = items
            .result
            .into_iter()
            .flat_map(|g| g.entries)
            .filter(|e| e.name.is_none())
            .map(|e| e.type_)
            .collect();
        bases.sort();
        bases.dedup();
        Ok(Self {
            leagues: leagues
                .result
                .into_iter()
                .filter(|l| l.realm.as_deref().is_none_or(|r| r == "poe2"))
                .map(|l| l.id)
                .collect(),
            stats: stat_map,
            bases,
            currency_names: statics
                .result
                .into_iter()
                .flat_map(|g| g.entries)
                .map(|e| (e.id, e.text))
                .collect(),
        })
    }

    /// The current softcore trade league, else the first one.
    pub fn default_league(&self) -> Option<&str> {
        self.leagues
            .iter()
            .find(|l| {
                !matches!(l.as_str(), "Standard" | "Hardcore")
                    && !l.starts_with("HC ")
                    && !l.contains("Hardcore")
            })
            .or(self.leagues.first())
            .map(String::as_str)
    }

    /// Longest known base type contained in a magic item's name.
    /// Whether the trade site knows this stat id.
    pub fn has_stat(&self, id: &str) -> bool {
        self.stats.values().flatten().any(|s| s.id == id)
    }

    pub fn find_base(&self, type_line: &str) -> Option<&str> {
        self.bases
            .iter()
            .filter(|b| type_line.contains(b.as_str()))
            .max_by_key(|b| b.len())
            .map(String::as_str)
    }

    pub fn currency_name<'a>(&'a self, id: &'a str) -> &'a str {
        self.currency_names.get(id).map_or(id, String::as_str)
    }
}

/// Reads `<cache>/<name>.json` if it's fresh, else downloads it. A stale
/// cache is used when the download fails.
fn cached(client: &TradeClient, cache_dir: Option<&Path>, name: &str) -> Result<String, TradeError> {
    let path: Option<PathBuf> = cache_dir.map(|d| d.join(format!("{name}.json")));
    let fresh = path
        .as_ref()
        .and_then(|p| std::fs::metadata(p).ok())
        .and_then(|m| m.modified().ok())
        .and_then(|t| SystemTime::now().duration_since(t).ok())
        .is_some_and(|age| age < MAX_AGE);
    if fresh && let Some(text) = path.as_ref().and_then(|p| std::fs::read_to_string(p).ok()) {
        return Ok(text);
    }
    match client.data(name) {
        Ok(text) => {
            if let Some(p) = &path {
                // Cache write failures only cost a re-download.
                if let Some(dir) = p.parent() {
                    let _ = std::fs::create_dir_all(dir);
                }
                let _ = std::fs::write(p, &text);
            }
            Ok(text)
        }
        Err(e) => path
            .as_ref()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .ok_or(e),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub fn sample() -> TradeData {
        TradeData::from_json(
            r##"{"result":[{"id":"Conquerors of Wraeclast","realm":"poe2"},{"id":"HC Conquerors of Wraeclast","realm":"poe2"},{"id":"Standard","realm":"poe2"}]}"##,
            r##"{"result":[
                {"id":"pseudo","entries":[{"id":"pseudo.pseudo_total_life","text":"+# total maximum Life"},
                    {"id":"pseudo.pseudo_total_elemental_resistance","text":"+#% total Elemental Resistance"}]},
                {"id":"explicit","entries":[
                    {"id":"explicit.stat_1","text":"# to maximum Mana"},
                    {"id":"explicit.stat_2","text":"#% to Cold Resistance"},
                    {"id":"explicit.stat_3","text":"#% increased Duration of Bleeding on You"},
                    {"id":"explicit.stat_4","text":"#% increased Armour"},
                    {"id":"explicit.stat_4l","text":"#% increased Armour (Local)"},
                    {"id":"explicit.stat_5","text":"Adds # to # Lightning Damage"},
                    {"id":"explicit.stat_9","text":"#% to Fire Resistance"},
                    {"id":"explicit.stat_10","text":"# to maximum Life"},
                    {"id":"explicit.stat_11","text":"#% to Critical Hit Chance"},
                    {"id":"explicit.stat_6","text":"Ignites you inflict spread to other Enemies that\nstay within 1.5 metres for 0.5 seconds"}
                ]},
                {"id":"implicit","entries":[{"id":"implicit.stat_7","text":"#% increased Rarity of Items found"}]},
                {"id":"fractured","entries":[{"id":"fractured.stat_2","text":"#% to Cold Resistance"}]},
                {"id":"enchant","entries":[{"id":"enchant.stat_8","text":"Allocates Cooked"}]}
            ]}"##,
            r##"{"result":[{"id":"accessory","entries":[{"type":"Gold Amulet"},{"type":"Gold Amulet","name":"Some Unique"}]},
                          {"id":"weapon","entries":[{"type":"Maul"},{"type":"Temple Maul"}]}]}"##,
            r##"{"result":[{"id":"Currency","entries":[{"id":"exalted","text":"Exalted Orb"}]}]}"##,
        )
        .unwrap()
    }

    #[test]
    fn indexes_and_resolves() {
        let d = sample();
        assert_eq!(d.default_league(), Some("Conquerors of Wraeclast"));
        assert_eq!(d.find_base("Crackling Temple Maul of the Brute"), Some("Temple Maul"));
        assert_eq!(d.currency_name("exalted"), "Exalted Orb");
        assert_eq!(d.currency_name("unknown"), "unknown");
        assert_eq!(d.stats["#% to Cold Resistance"].len(), 2);
        assert!(!d.bases.iter().any(|b| b == "Some Unique"));
    }
}
