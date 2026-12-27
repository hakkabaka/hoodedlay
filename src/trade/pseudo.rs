//! Pseudo totals: the trade site's summed stats (`+#% total Elemental
//! Resistance`, `+# total maximum Life`, …), computed from an item's mods.
//!
//! An exact mod-by-mod search rarely finds anything for a rare, because no
//! other item has the same mods. Totals compare items the way players do:
//! three single resistances and one "all Elemental Resistances" mod can be
//! worth the same.

use std::sync::LazyLock;

use regex::Regex;

use crate::item::Item;

/// One pseudo stat with the item's total for it.
#[derive(Debug, Clone, PartialEq)]
pub struct Total {
    pub id: &'static str,
    /// Shown in the filter list, `#` replaced by the value.
    pub label: &'static str,
    pub value: f64,
    /// Searched by default. Mods it sums are then left out of the search.
    pub default_on: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Key {
    Fire,
    Cold,
    Lightning,
    Chaos,
    Str,
    Dex,
    Int,
    Life,
    Mana,
    EnergyShield,
    MoveSpeed,
}

const KEYS: usize = 11;

/// What the trade site sums, and which totals are searched by default.
/// Resistances, life, energy shield and movement speed are what most rare
/// prices hang on; attributes and mana stay individual mods.
const DEFS: &[(&str, &str, &[Key], bool)] = &[
    ("pseudo.pseudo_total_elemental_resistance", "+#% total Elemental Resistance", &[Key::Fire, Key::Cold, Key::Lightning], true),
    ("pseudo.pseudo_total_chaos_resistance", "+#% total to Chaos Resistance", &[Key::Chaos], true),
    ("pseudo.pseudo_total_life", "+# total maximum Life", &[Key::Life], true),
    ("pseudo.pseudo_total_energy_shield", "+# total maximum Energy Shield", &[Key::EnergyShield], true),
    ("pseudo.pseudo_increased_movement_speed", "#% increased Movement Speed", &[Key::MoveSpeed], true),
    ("pseudo.pseudo_total_resistance", "+#% total Resistance", &[Key::Fire, Key::Cold, Key::Lightning, Key::Chaos], false),
    ("pseudo.pseudo_total_fire_resistance", "+#% total to Fire Resistance", &[Key::Fire], false),
    ("pseudo.pseudo_total_cold_resistance", "+#% total to Cold Resistance", &[Key::Cold], false),
    ("pseudo.pseudo_total_lightning_resistance", "+#% total to Lightning Resistance", &[Key::Lightning], false),
    ("pseudo.pseudo_total_attributes", "+# total to Attributes", &[Key::Str, Key::Dex, Key::Int], false),
    ("pseudo.pseudo_total_strength", "+# total to Strength", &[Key::Str], false),
    ("pseudo.pseudo_total_dexterity", "+# total to Dexterity", &[Key::Dex], false),
    ("pseudo.pseudo_total_intelligence", "+# total to Intelligence", &[Key::Int], false),
    ("pseudo.pseudo_total_mana", "+# total maximum Mana", &[Key::Mana], false),
];

static RES: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^([+-]?\d+)% to (Fire|Cold|Lightning|Chaos)(?: and (Fire|Cold|Lightning|Chaos))? Resistances?$").unwrap()
});
static ALL_RES: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^([+-]?\d+)% to all Elemental Resistances$").unwrap());
static ATTR: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^([+-]?\d+) to (Strength|Dexterity|Intelligence)(?: and (Strength|Dexterity|Intelligence))?$").unwrap()
});
static ALL_ATTR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^([+-]?\d+) to all Attributes$").unwrap());
static FLAT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^([+-]?\d+) to maximum (Life|Mana|Energy Shield)$").unwrap());
static MOVE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(\d+)% increased Movement Speed$").unwrap());

fn key(word: &str) -> Option<Key> {
    Some(match word {
        "Fire" => Key::Fire,
        "Cold" => Key::Cold,
        "Lightning" => Key::Lightning,
        "Chaos" => Key::Chaos,
        "Strength" => Key::Str,
        "Dexterity" => Key::Dex,
        "Intelligence" => Key::Int,
        "Life" => Key::Life,
        "Mana" => Key::Mana,
        "Energy Shield" => Key::EnergyShield,
        _ => return None,
    })
}

/// What one mod line adds to which keys.
fn contributions(text: &str, local_props: bool) -> Vec<(Key, f64)> {
    let num = |c: &regex::Captures| c[1].parse::<f64>().unwrap_or(0.0);
    let pair = |c: &regex::Captures| {
        let v = num(c);
        [c.get(2), c.get(3)]
            .into_iter()
            .flatten()
            .filter_map(|m| key(m.as_str()))
            .map(|k| (k, v))
            .collect()
    };
    if let Some(c) = RES.captures(text) {
        return pair(&c);
    }
    if let Some(c) = ALL_RES.captures(text) {
        let v = num(&c);
        return vec![(Key::Fire, v), (Key::Cold, v), (Key::Lightning, v)];
    }
    if let Some(c) = ATTR.captures(text) {
        return pair(&c);
    }
    if let Some(c) = ALL_ATTR.captures(text) {
        let v = num(&c);
        return vec![(Key::Str, v), (Key::Dex, v), (Key::Int, v)];
    }
    if let Some(c) = FLAT.captures(text) {
        let k = key(&c[2]);
        // On armour, flat energy shield is local: it raises the item's own
        // energy shield, which the pseudo total doesn't count.
        if k == Some(Key::EnergyShield) && local_props {
            return Vec::new();
        }
        return k.map(|k| vec![(k, num(&c))]).unwrap_or_default();
    }
    if let Some(c) = MOVE.captures(text) {
        return vec![(Key::MoveSpeed, num(&c))];
    }
    Vec::new()
}

fn index(k: Key) -> usize {
    k as usize
}

/// The item's pseudo totals (non-zero, and `known` to the trade site), and
/// for each mod line whether a default-on total already sums it.
pub fn totals(item: &Item, known: impl Fn(&str) -> bool) -> (Vec<Total>, Vec<bool>) {
    let mut sums = [0.0; KEYS];
    let mut seen = [false; KEYS];
    let per_line: Vec<Vec<(Key, f64)>> =
        item.mods.iter().map(|m| contributions(&m.text, item.has_local_props)).collect();
    for (k, v) in per_line.iter().flatten() {
        sums[index(*k)] += v;
        seen[index(*k)] = true;
    }
    let totals: Vec<Total> = DEFS
        .iter()
        .filter(|(_, _, keys, _)| keys.iter().any(|k| seen[index(*k)]))
        .map(|&(id, label, keys, default_on)| Total {
            id,
            label,
            value: keys.iter().map(|k| sums[index(*k)]).sum(),
            default_on,
        })
        .filter(|t| t.value != 0.0 && known(t.id))
        .collect();
    // An optional total equal to a searched one adds nothing: one cold
    // resistance mod is also the elemental and the overall total.
    let searched: Vec<f64> = totals.iter().filter(|t| t.default_on).map(|t| t.value).collect();
    let totals: Vec<Total> = totals.into_iter().filter(|t| t.default_on || !searched.contains(&t.value)).collect();
    let on = |k: Key| {
        totals.iter().any(|t| {
            t.default_on && DEFS.iter().any(|(id, _, keys, _)| *id == t.id && keys.contains(&k))
        })
    };
    let covered = per_line.iter().map(|c| !c.is_empty() && c.iter().all(|(k, _)| on(*k))).collect();
    (totals, covered)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::item::parse;

    fn value(totals: &[Total], id: &str) -> Option<f64> {
        totals.iter().find(|t| t.id == id).map(|t| t.value)
    }

    #[test]
    fn sums_resistances_attributes_and_life() {
        let item = parse(
            "Item Class: Rings\nRarity: Rare\nX\nRuby Ring\n--------\n\
             +8% to Fire Resistance (implicit)\n--------\n\
             +30% to Fire Resistance\n+12% to all Elemental Resistances\n+15% to Cold and Lightning Resistances\n\
             -10% to Chaos Resistance\n+20 to Strength and Dexterity\n+60 to maximum Life\n+5% to Critical Hit Chance\n",
        )
        .unwrap();
        let (totals, covered) = totals(&item, |_| true);
        // 8 + 30 + 12*3 + 15*2
        assert_eq!(value(&totals, "pseudo.pseudo_total_elemental_resistance"), Some(104.0));
        assert_eq!(value(&totals, "pseudo.pseudo_total_fire_resistance"), Some(50.0));
        assert_eq!(value(&totals, "pseudo.pseudo_total_chaos_resistance"), Some(-10.0));
        assert_eq!(value(&totals, "pseudo.pseudo_total_resistance"), Some(94.0));
        assert_eq!(value(&totals, "pseudo.pseudo_total_strength"), Some(20.0));
        assert_eq!(value(&totals, "pseudo.pseudo_total_attributes"), Some(40.0));
        assert_eq!(value(&totals, "pseudo.pseudo_total_life"), Some(60.0));
        assert_eq!(value(&totals, "pseudo.pseudo_total_mana"), None);
        let texts: Vec<_> = item.mods.iter().zip(&covered).filter(|(_, c)| !**c).map(|(m, _)| m.text.as_str()).collect();
        assert_eq!(texts, ["+20 to Strength and Dexterity", "+5% to Critical Hit Chance"]);
    }

    #[test]
    fn hides_optional_totals_that_repeat_a_searched_one() {
        let item = parse("Item Class: Rings\nRarity: Rare\nX\nGold Ring\n--------\n+37% to Cold Resistance\n").unwrap();
        let ids: Vec<_> = totals(&item, |_| true).0.into_iter().map(|t| t.id).collect();
        assert_eq!(ids, ["pseudo.pseudo_total_elemental_resistance"]);
    }

    #[test]
    fn flat_energy_shield_on_armour_is_local() {
        let armour = parse(
            "Item Class: Helmets\nRarity: Rare\nX\nTiara\n--------\nEnergy Shield: 120\n--------\n+40 to maximum Energy Shield\n",
        )
        .unwrap();
        assert!(totals(&armour, |_| true).0.is_empty());
        let amulet = parse("Item Class: Amulets\nRarity: Rare\nX\nGold Amulet\n--------\n+40 to maximum Energy Shield\n").unwrap();
        assert_eq!(value(&totals(&amulet, |_| true).0, "pseudo.pseudo_total_energy_shield"), Some(40.0));
    }
}
