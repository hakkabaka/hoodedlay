//! Turns a parsed item into an editable trade search.

use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Map, Value, json};

use super::data::TradeData;
use super::pseudo;
use crate::item::{Item, ModKind, ModLine, Rarity};

/// Default min = rolled value minus this fraction.
pub const DEFAULT_TOLERANCE: f64 = 0.1;

static NUMBER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\d+(?:\.\d+)?").unwrap());

#[derive(Debug, Clone, PartialEq)]
pub struct StatFilter {
    /// The mod as shown on the item.
    pub text: String,
    pub kind: ModKind,
    pub stat_id: String,
    /// The rolled value (average for "# to #"); `None` for text-only mods.
    pub value: Option<f64>,
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub enabled: bool,
    pub mode: Mode,
}

/// How a ticked mod takes part in the search.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Every listing must have it.
    Required,
    /// One of the item's "similar" mods: a listing needs only
    /// [`Search::similar_min`] of them, so near matches count.
    Similar,
}

/// An optional numeric filter the user can switch on.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Toggle {
    pub enabled: bool,
    pub value: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Search {
    pub name: Option<String>,
    pub base: Option<String>,
    /// Trade rarity option: `unique`, `nonunique`, or none.
    pub rarity: Option<&'static str>,
    pub stats: Vec<StatFilter>,
    /// Pseudo totals (`+#% total Elemental Resistance`), always required.
    pub totals: Vec<StatFilter>,
    /// How many ticked [`Mode::Similar`] mods a listing needs.
    pub similar_min: u32,
    /// Mod lines that matched no trade stat (shown, not searchable).
    pub unmatched: Vec<String>,
    pub item_level: Option<Toggle>,
    pub gem_level: Option<Toggle>,
    pub corrupted: Option<bool>,
}

impl Search {
    pub fn from_item(item: &Item, data: &TradeData, tolerance: f64) -> Self {
        let (name, base, rarity) = match item.rarity {
            Rarity::Unique => (item.name.clone(), Some(item.type_line.clone()), Some("unique")),
            Rarity::Rare => (None, Some(item.type_line.clone()), Some("nonunique")),
            Rarity::Normal => (
                None,
                Some(
                    item.type_line
                        .strip_prefix("Superior ")
                        .unwrap_or(&item.type_line)
                        .to_owned(),
                ),
                Some("nonunique"),
            ),
            Rarity::Magic => (
                None,
                data.find_base(&item.type_line).map(str::to_owned),
                Some("nonunique"),
            ),
            Rarity::Currency | Rarity::Gem | Rarity::Other => {
                (None, Some(item.type_line.clone()), None)
            }
        };

        // Rares and magic items: compare by totals plus "most of the other
        // mods", since an exact copy of the item is rarely listed.
        let market = matches!(item.rarity, Rarity::Rare | Rarity::Magic) && !item.unidentified;
        let (found_totals, covered) = if market { pseudo::totals(item, |id| data.has_stat(id)) } else { (Vec::new(), Vec::new()) };
        let totals: Vec<StatFilter> = found_totals
            .iter()
            .map(|t| {
                let (min, max) = default_bounds(Some(t.value), tolerance);
                StatFilter {
                    text: t.label.replace('#', &fmt_value(t.value)),
                    kind: ModKind::Explicit,
                    stat_id: t.id.to_owned(),
                    value: Some(t.value),
                    min,
                    max,
                    enabled: t.default_on,
                    mode: Mode::Required,
                }
            })
            .collect();
        let covered_by = |i: usize| covered.get(i).copied().unwrap_or(false);

        let mut stats = Vec::new();
        let mut unmatched = Vec::new();
        let mut i = 0;
        while i < item.mods.len() {
            let line = &item.mods[i];
            if let Some(f) = match_mod(line, &line.text, item, data, tolerance) {
                stats.push(market_defaults(f, market, covered_by(i)));
                i += 1;
                continue;
            }
            // Some stats wrap onto two lines.
            if let Some(next) = item.mods.get(i + 1) {
                let joined = format!("{}\n{}", line.text, next.text);
                if let Some(f) = match_mod(line, &joined, item, data, tolerance) {
                    stats.push(market_defaults(f, market, false));
                    i += 2;
                    continue;
                }
            }
            if item.rarity != Rarity::Gem && item.rarity != Rarity::Currency {
                unmatched.push(line.text.clone());
            }
            i += 1;
        }

        let equipment = matches!(item.rarity, Rarity::Normal | Rarity::Magic | Rarity::Rare);
        let similar = stats.iter().filter(|f| f.enabled && f.mode == Mode::Similar).count() as u32;
        Self {
            name,
            base,
            rarity,
            stats,
            totals,
            similar_min: similar.div_ceil(2).max(1),
            unmatched,
            item_level: item
                .item_level
                .filter(|_| equipment)
                .map(|value| Toggle { enabled: false, value }),
            gem_level: item.gem_level.map(|value| Toggle { enabled: true, value }),
            corrupted: item.corrupted.then_some(true),
        }
    }

    pub fn to_json(&self, status: &str) -> Value {
        let mut query = Map::new();
        query.insert("status".into(), json!({ "option": status }));
        if let Some(n) = &self.name {
            query.insert("name".into(), json!(n));
        }
        if let Some(b) = &self.base {
            query.insert("type".into(), json!(b));
        }
        let filter = |f: &StatFilter| {
            let mut value = Map::new();
            if let Some(min) = f.min {
                value.insert("min".into(), json!(min));
            }
            if let Some(max) = f.max {
                value.insert("max".into(), json!(max));
            }
            json!({ "id": f.stat_id, "value": value, "disabled": false })
        };
        let required: Vec<Value> = self
            .totals
            .iter()
            .chain(&self.stats)
            .filter(|f| f.enabled && f.mode == Mode::Required)
            .map(filter)
            .collect();
        let similar: Vec<Value> =
            self.stats.iter().filter(|f| f.enabled && f.mode == Mode::Similar).map(filter).collect();
        let mut groups = vec![json!({ "type": "and", "filters": required })];
        if !similar.is_empty() {
            let min = self.similar_min.clamp(1, similar.len() as u32);
            groups.push(json!({ "type": "count", "filters": similar, "value": { "min": min } }));
        }
        query.insert("stats".into(), Value::Array(groups));

        let mut type_filters = Map::new();
        if let Some(r) = self.rarity {
            type_filters.insert("rarity".into(), json!({ "option": r }));
        }
        if let Some(t) = self.item_level.filter(|t| t.enabled) {
            type_filters.insert("ilvl".into(), json!({ "min": t.value }));
        }
        let mut misc_filters = Map::new();
        if let Some(t) = self.gem_level.filter(|t| t.enabled) {
            misc_filters.insert("gem_level".into(), json!({ "min": t.value }));
        }
        if let Some(c) = self.corrupted {
            misc_filters.insert("corrupted".into(), json!({ "option": c.to_string() }));
        }
        let mut groups = Map::new();
        if !type_filters.is_empty() {
            groups.insert("type_filters".into(), json!({ "filters": type_filters }));
        }
        if !misc_filters.is_empty() {
            groups.insert("misc_filters".into(), json!({ "filters": misc_filters }));
        }
        if !groups.is_empty() {
            query.insert("filters".into(), Value::Object(groups));
        }
        json!({ "query": query, "sort": { "price": "asc" } })
    }
}

/// Finds the trade stat for a mod line.
fn match_mod(
    line: &ModLine,
    text: &str,
    item: &Item,
    data: &TradeData,
    tolerance: f64,
) -> Option<StatFilter> {
    let values: Vec<f64> = NUMBER
        .find_iter(text)
        .filter_map(|m| m.as_str().parse().ok())
        .collect();
    let template = NUMBER.replace_all(text, "#").into_owned();

    // (candidate template, sign of the value, uses the numbers)
    let mut candidates: Vec<(String, f64, bool)> = Vec::new();
    for (t, sign) in [
        (template.clone(), 1.0),
        (template.replace(" reduced ", " increased "), -1.0),
        (template.replace(" less ", " more "), -1.0),
    ] {
        if sign < 0.0 && t == template {
            continue;
        }
        if let Some(stripped) = t.strip_prefix('+') {
            candidates.push((stripped.to_owned(), sign, true));
        }
        candidates.push((t, sign, true));
    }
    // Literal text, for stats with fixed numbers or no numbers at all.
    candidates.push((text.to_owned(), 1.0, false));

    let groups: &[&str] = match line.kind {
        ModKind::Desecrated | ModKind::Crafted | ModKind::Fractured => {
            &[line.kind.trade_group(), "explicit"]
        }
        _ => &[line.kind.trade_group()],
    };
    for (template, sign, numeric) in candidates {
        let local = format!("{template} (Local)");
        let names: Vec<&str> = if item.has_local_props {
            vec![&local, &template]
        } else {
            vec![&template]
        };
        for group in groups {
            for name in &names {
                let Some(stat) = data
                    .stats
                    .get(*name)
                    .and_then(|refs| refs.iter().find(|r| r.group == *group))
                else {
                    continue;
                };
                let value = (numeric && !values.is_empty())
                    .then(|| sign * values.iter().sum::<f64>() / values.len() as f64);
                let (min, max) = default_bounds(value, tolerance);
                return Some(StatFilter {
                    text: line.text.clone(),
                    kind: line.kind,
                    stat_id: stat.id.clone(),
                    value,
                    min,
                    max,
                    enabled: default_enabled(item.rarity, line.kind),
                    mode: Mode::Required,
                });
            }
        }
    }
    None
}

/// For the market search: mods a searched total already sums are left out,
/// and the item's other explicit mods become "similar" (most must match).
/// Fractured mods stay required: they can't be rerolled away.
fn market_defaults(mut f: StatFilter, market: bool, covered: bool) -> StatFilter {
    if !market || !f.enabled {
        return f;
    }
    if f.kind == ModKind::Fractured {
        return f;
    }
    if covered {
        f.enabled = false;
    } else {
        f.mode = Mode::Similar;
    }
    f
}

fn fmt_value(v: f64) -> String {
    if v.fract() == 0.0 { format!("{v:.0}") } else { format!("{v:.1}") }
}

/// Positive rolls get a floor below the roll; negative ones ("reduced")
/// a ceiling above it, so better rolls still match.
fn default_bounds(value: Option<f64>, tolerance: f64) -> (Option<f64>, Option<f64>) {
    let Some(v) = value else {
        return (None, None);
    };
    let scaled = v * (1.0 - tolerance);
    let round = |x: f64, up: bool| {
        if v.fract() == 0.0 {
            if up { x.ceil() } else { x.floor() }
        } else {
            let x10 = x * 10.0;
            (if up { x10.ceil() } else { x10.floor() }) / 10.0
        }
    };
    if v >= 0.0 {
        (Some(round(scaled, false)), None)
    } else {
        (None, Some(round(scaled, true)))
    }
}

fn default_enabled(rarity: Rarity, kind: ModKind) -> bool {
    // Uniques are found by name; their rolls narrow the search a lot.
    rarity != Rarity::Unique
        && matches!(
            kind,
            ModKind::Explicit | ModKind::Fractured | ModKind::Desecrated | ModKind::Crafted
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::item::parse;
    use crate::trade::data::tests::sample;

    fn item(text: &str) -> Item {
        parse(text).unwrap()
    }

    #[test]
    fn rare_amulet_maps_every_mod() {
        let it = item(
            "Item Class: Amulets\nRarity: Rare\nGrim Charm\nGold Amulet\n--------\nItem Level: 81\n--------\n\
             Allocates Cooked (enchant)\n--------\n{ Implicit Modifier }\n18(12-20)% increased Rarity of Items found\n--------\n\
             +90(90-104) to maximum Mana\n{ Fractured Suffix Modifier \"of the Ice\" (Tier: 2) }\n+37(36-40)% to Cold Resistance\n\
             48(50-46)% reduced Duration of Bleeding on You\nSome flavour text\n",
        );
        let s = Search::from_item(&it, &sample(), DEFAULT_TOLERANCE);
        assert_eq!(s.base.as_deref(), Some("Gold Amulet"));
        assert_eq!(s.rarity, Some("nonunique"));
        let ids: Vec<(&str, Option<f64>, Option<f64>, bool)> = s
            .stats
            .iter()
            .map(|f| (f.stat_id.as_str(), f.min, f.max, f.enabled))
            .collect();
        assert_eq!(
            ids,
            vec![
                ("enchant.stat_8", None, None, false),
                ("implicit.stat_7", Some(16.0), None, false),
                ("explicit.stat_1", Some(81.0), None, true),
                ("fractured.stat_2", Some(33.0), None, true),
                ("explicit.stat_3", None, Some(-43.0), true),
            ]
        );
        assert_eq!(s.unmatched, vec!["Some flavour text".to_owned()]);
        let modes: Vec<Mode> = s.stats.iter().map(|f| f.mode).collect();
        // Fractured stays required (the last line has no header of its own,
        // so it's in the fractured block); other explicit mods only need to
        // be similar.
        assert_eq!(modes, [Mode::Required, Mode::Required, Mode::Similar, Mode::Required, Mode::Required]);
        assert_eq!(s.item_level, Some(Toggle { enabled: false, value: 81 }));
    }

    #[test]
    fn local_stats_and_magic_base() {
        let it = item(
            "Item Class: Two Hand Maces\nRarity: Magic\nCrackling Temple Maul of the Brute\n--------\nPhysical Damage: 35-72\n--------\n\
             Adds 1(1-4) to 50(46-66) Lightning Damage\n20% increased Armour\n",
        );
        let s = Search::from_item(&it, &sample(), DEFAULT_TOLERANCE);
        assert_eq!(s.base.as_deref(), Some("Temple Maul"));
        assert_eq!(s.stats[0].stat_id, "explicit.stat_5");
        assert_eq!(s.stats[0].value, Some(25.5));
        assert_eq!(s.stats[0].min, Some(22.9));
        assert_eq!(s.stats[1].stat_id, "explicit.stat_4l");
    }

    #[test]
    fn two_line_stat_with_literal_numbers() {
        let it = item(
            "Item Class: Rings\nRarity: Rare\nX\nGold Ring\n--------\n\
             Ignites you inflict spread to other Enemies that\nstay within 1.5 metres for 0.5 seconds\n",
        );
        let s = Search::from_item(&it, &sample(), DEFAULT_TOLERANCE);
        assert_eq!(s.stats.len(), 1);
        assert_eq!(s.stats[0].stat_id, "explicit.stat_6");
        assert_eq!(s.stats[0].min, None);
    }

    #[test]
    fn unique_and_corrupted_json() {
        let it = item(
            "Item Class: Amulets\nRarity: Unique\nSome Unique\nGold Amulet\n--------\n+90 to maximum Mana\n--------\nCorrupted\n",
        );
        let s = Search::from_item(&it, &sample(), DEFAULT_TOLERANCE);
        assert!(!s.stats[0].enabled);
        let j = s.to_json("online");
        assert_eq!(j["query"]["name"], "Some Unique");
        assert_eq!(j["query"]["type"], "Gold Amulet");
        assert_eq!(j["query"]["status"]["option"], "online");
        assert_eq!(j["query"]["filters"]["type_filters"]["filters"]["rarity"]["option"], "unique");
        assert_eq!(j["query"]["filters"]["misc_filters"]["filters"]["corrupted"]["option"], "true");
        assert_eq!(j["query"]["stats"][0]["filters"].as_array().unwrap().len(), 0);
        assert_eq!(j["sort"]["price"], "asc");
    }

    #[test]
    fn enabled_stat_serializes_min() {
        let it = item("Item Class: Amulets\nRarity: Rare\nX\nGold Amulet\n--------\n+90 to maximum Mana\n");
        let mut s = Search::from_item(&it, &sample(), DEFAULT_TOLERANCE);
        s.stats[0].mode = Mode::Required;
        let f = &s.to_json("securable")["query"]["stats"][0]["filters"][0];
        assert_eq!(f["id"], "explicit.stat_1");
        assert_eq!(f["value"]["min"], 81.0);
    }

    /// No other ring has these exact mods: search by the totals they add up
    /// to, plus most of the rest.
    #[test]
    fn rare_searches_totals_and_most_other_mods() {
        let it = item(
            "Item Class: Rings\nRarity: Rare\nX\nGold Ring\n--------\n+30% to Cold Resistance\n+25% to Fire Resistance\n\
             +60 to maximum Life\n+90 to maximum Mana\n+5% to Critical Hit Chance\n48% reduced Duration of Bleeding on You\n",
        );
        let s = Search::from_item(&it, &sample(), DEFAULT_TOLERANCE);
        let totals: Vec<_> = s.totals.iter().map(|f| (f.stat_id.as_str(), f.text.as_str(), f.min, f.enabled)).collect();
        assert_eq!(totals, [
            ("pseudo.pseudo_total_elemental_resistance", "+55% total Elemental Resistance", Some(49.0), true),
            ("pseudo.pseudo_total_life", "+60 total maximum Life", Some(54.0), true),
        ]);
        let mods: Vec<_> = s.stats.iter().map(|f| (f.stat_id.as_str(), f.enabled, f.mode)).collect();
        assert_eq!(mods, [
            ("explicit.stat_2", false, Mode::Required),
            ("explicit.stat_9", false, Mode::Required),
            ("explicit.stat_10", false, Mode::Required),
            ("explicit.stat_1", true, Mode::Similar),
            ("explicit.stat_11", true, Mode::Similar),
            ("explicit.stat_3", true, Mode::Similar),
        ]);
        assert_eq!(s.similar_min, 2);

        let j = s.to_json("online");
        let groups = j["query"]["stats"].as_array().unwrap();
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0]["type"], "and");
        let required: Vec<_> = groups[0]["filters"].as_array().unwrap().iter().map(|f| f["id"].clone()).collect();
        assert_eq!(required, ["pseudo.pseudo_total_elemental_resistance", "pseudo.pseudo_total_life"]);
        assert_eq!(groups[1]["type"], "count");
        assert_eq!(groups[1]["value"]["min"], 2);
        assert_eq!(groups[1]["filters"].as_array().unwrap().len(), 3);
    }

    #[test]
    fn count_minimum_never_exceeds_the_ticked_mods() {
        let it = item("Item Class: Rings\nRarity: Rare\nX\nGold Ring\n--------\n+90 to maximum Mana\n+5% to Critical Hit Chance\n");
        let mut s = Search::from_item(&it, &sample(), DEFAULT_TOLERANCE);
        s.similar_min = 5;
        s.stats[1].enabled = false;
        assert_eq!(s.to_json("online")["query"]["stats"][1]["value"]["min"], 1);
        s.stats[0].enabled = false;
        assert_eq!(s.to_json("online")["query"]["stats"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn uniques_keep_the_exact_search() {
        let it = item("Item Class: Amulets\nRarity: Unique\nSome Unique\nGold Amulet\n--------\n+60 to maximum Life\n");
        let s = Search::from_item(&it, &sample(), DEFAULT_TOLERANCE);
        assert!(s.totals.is_empty());
        assert!(s.stats.iter().all(|f| f.mode == Mode::Required));
    }
}
