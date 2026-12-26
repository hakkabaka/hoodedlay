//! Parser for the item text PoE 2 puts on the clipboard (Ctrl+C or the
//! advanced Ctrl+Alt+C with `{ Prefix Modifier … }` headers).
//!
//! The parser has no game data: it only splits the text into header,
//! properties and candidate mod lines. Matching mod lines to trade stats
//! happens in `trade::query`, where the stat list is available.

use std::sync::LazyLock;

use regex::Regex;

const SEPARATOR: &str = "--------";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rarity {
    Normal,
    Magic,
    Rare,
    Unique,
    Currency,
    Gem,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModKind {
    Explicit,
    Implicit,
    Rune,
    Enchant,
    Fractured,
    Desecrated,
    Crafted,
}

impl ModKind {
    /// The stat group id on the trade site.
    pub fn trade_group(self) -> &'static str {
        match self {
            ModKind::Explicit => "explicit",
            ModKind::Implicit => "implicit",
            ModKind::Rune => "rune",
            ModKind::Enchant => "enchant",
            ModKind::Fractured => "fractured",
            ModKind::Desecrated => "desecrated",
            ModKind::Crafted => "crafted",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ModKind::Explicit => "",
            ModKind::Implicit => "implicit",
            ModKind::Rune => "augment",
            ModKind::Enchant => "enchant",
            ModKind::Fractured => "fractured",
            ModKind::Desecrated => "desecrated",
            ModKind::Crafted => "crafted",
        }
    }
}

/// A line that may be a mod. Most are; flavour text and unknown lines
/// simply won't match any trade stat later.
#[derive(Debug, Clone, PartialEq)]
pub struct ModLine {
    /// Cleaned text: no roll ranges, markers or `[a|b]` markup.
    pub text: String,
    pub kind: ModKind,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub class: Option<String>,
    pub rarity: Rarity,
    /// The unique or rare name; `None` for one-line headers.
    pub name: Option<String>,
    /// The second header line, or the only one. For magic items this is the
    /// full name with affixes; the base is resolved later with game data.
    pub type_line: String,
    pub item_level: Option<u32>,
    pub gem_level: Option<u32>,
    pub stack_size: Option<u32>,
    pub corrupted: bool,
    pub unidentified: bool,
    /// Has armour or weapon properties, so local stats apply.
    pub has_local_props: bool,
    pub mods: Vec<ModLine>,
}

#[derive(Debug, thiserror::Error, PartialEq)]
pub enum ParseError {
    #[error("not PoE item text (no \"Rarity:\" line)")]
    NotAnItem,
}

static RANGE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\(-?\d+(?:\.\d+)?-\d+(?:\.\d+)?\)").unwrap());
static MARKUP: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\[(?:[^\]|]*\|)?([^\]|]*)\]").unwrap());
static LEADING_NUM: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\d+").unwrap());

/// Properties that mean the item's stats are "local" (armour, weapons).
const LOCAL_PROPS: &[&str] = &[
    "Armour:",
    "Evasion Rating:",
    "Energy Shield:",
    "Physical Damage:",
    "Attacks per Second:",
    "Block chance:",
];

/// Lines that are flags, not mods.
const FLAG_LINES: &[&str] = &[
    "Corrupted",
    "Unidentified",
    "Fractured Item",
    "Mirrored",
    "Sanctified",
    "Split",
    "Unmodifiable",
];

pub fn parse(text: &str) -> Result<Item, ParseError> {
    let text = text.replace("\r\n", "\n");
    let sections: Vec<Vec<&str>> = text
        .split(SEPARATOR)
        .map(|s| s.lines().map(str::trim).filter(|l| !l.is_empty()).collect())
        .filter(|s: &Vec<&str>| !s.is_empty())
        .collect();
    let header = sections.first().ok_or(ParseError::NotAnItem)?;

    let mut class = None;
    let mut rarity = None;
    let mut names = Vec::new();
    for line in header {
        if let Some(v) = line.strip_prefix("Item Class: ") {
            class = Some(v.to_owned());
        } else if let Some(v) = line.strip_prefix("Rarity: ") {
            rarity = Some(parse_rarity(v));
        } else {
            names.push(line.to_string());
        }
    }
    let rarity = rarity.ok_or(ParseError::NotAnItem)?;
    let (name, type_line) = match names.len() {
        0 => return Err(ParseError::NotAnItem),
        1 => (None, names.remove(0)),
        _ => {
            let type_line = names.remove(1);
            (Some(names.remove(0)), type_line)
        }
    };

    let mut item = Item {
        class,
        rarity,
        name,
        type_line,
        item_level: None,
        gem_level: None,
        stack_size: None,
        corrupted: false,
        unidentified: false,
        has_local_props: false,
        mods: Vec::new(),
    };

    for section in &sections[1..] {
        let mut kind_from_header = None;
        for line in section {
            if let Some(rest) = line.strip_prefix('{') {
                kind_from_header = Some(header_kind(rest));
                continue;
            }
            if let Some(v) = line.strip_prefix("Item Level: ") {
                item.item_level = first_number(v);
            } else if let Some(v) = line.strip_prefix("Stack Size: ") {
                // "Stack Size: 12/40"
                item.stack_size = first_number(v);
            } else if let Some(v) = line.strip_prefix("Level: ") {
                if item.rarity == Rarity::Gem {
                    item.gem_level = first_number(v);
                }
            } else if *line == "Corrupted" {
                item.corrupted = true;
            } else if line.starts_with("Unidentified") {
                item.unidentified = true;
            } else if LOCAL_PROPS.iter().any(|p| line.starts_with(p)) {
                item.has_local_props = true;
            } else if is_non_mod(line) {
                // property, requirement, note, flag
            } else {
                let (text, marker) = clean_mod_line(line);
                let kind = marker.or(kind_from_header).unwrap_or(ModKind::Explicit);
                item.mods.push(ModLine { text, kind });
            }
        }
    }
    Ok(item)
}

fn parse_rarity(v: &str) -> Rarity {
    match v {
        "Normal" => Rarity::Normal,
        "Magic" => Rarity::Magic,
        "Rare" => Rarity::Rare,
        "Unique" => Rarity::Unique,
        "Currency" => Rarity::Currency,
        "Gem" => Rarity::Gem,
        _ => Rarity::Other,
    }
}

/// `{ Fractured Suffix Modifier "of the Ice" (Tier: 2) — … }`
fn header_kind(header: &str) -> ModKind {
    let h = header.trim_start();
    if h.starts_with("Implicit") {
        ModKind::Implicit
    } else if h.starts_with("Fractured") {
        ModKind::Fractured
    } else if h.starts_with("Desecrated") {
        ModKind::Desecrated
    } else if h.starts_with("Crafted") {
        ModKind::Crafted
    } else {
        ModKind::Explicit
    }
}

fn is_non_mod(line: &str) -> bool {
    FLAG_LINES.contains(&line)
        || line.starts_with("Requires")
        || line.starts_with("Note:")
        // "Key: value" properties. Mods with a colon (e.g. "Grants Skill:")
        // are left out for now.
        || line
            .split_once(": ")
            .is_some_and(|(key, _)| !key.is_empty() && key.chars().all(|c| c.is_alphabetic() || c == ' ' || c == '\''))
}

/// Strips roll ranges, markup and the trailing `(rune)`-style marker.
fn clean_mod_line(line: &str) -> (String, Option<ModKind>) {
    let mut s = line.replace(" — Unscalable Value", "");
    let mut marker = None;
    for (suffix, kind) in [
        (" (implicit)", ModKind::Implicit),
        (" (rune)", ModKind::Rune),
        (" (enchant)", ModKind::Enchant),
        (" (crafted)", ModKind::Crafted),
        (" (fractured)", ModKind::Fractured),
        (" (desecrated)", ModKind::Desecrated),
    ] {
        if let Some(stripped) = s.strip_suffix(suffix) {
            s = stripped.to_owned();
            marker = Some(kind);
            break;
        }
    }
    let s = RANGE.replace_all(&s, "");
    let s = MARKUP.replace_all(&s, "$1");
    (s.into_owned(), marker)
}

fn first_number(s: &str) -> Option<u32> {
    LEADING_NUM.find(s)?.as_str().parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    const RARE_ADVANCED: &str = "Item Class: Amulets
Rarity: Rare
Grim Charm
Gold Amulet
--------
Requires: Level 60
--------
Item Level: 81
--------
Allocates Cooked (enchant)
--------
{ Implicit Modifier }
18(12-20)% increased Rarity of Items found
--------
{ Prefix Modifier \"Gentian\" (Tier: 6) — Mana }
+90(90-104) to maximum Mana
{ Fractured Suffix Modifier \"of the Ice\" (Tier: 2) — Elemental, Cold, Resistance }
+37(36-40)% to Cold Resistance
{ Suffix Modifier \"of Allaying\" (Tier: 3) — Physical, Ailment }
48(50-46)% reduced Duration of Bleeding on You
--------
Fractured Item
--------
Note: ~b/o 10 divine
";

    const ARMOUR_PLAIN: &str = "Item Class: Body Armours
Rarity: Rare
Hate Shell
Soldier Cuirass
--------
Quality: +20% (augmented)
Armour: 3075 (augmented)
--------
Requires: Level 65, 121 (unmet) Str
--------
Sockets: S S S
--------
Item Level: 80
--------
54% increased Armour, Evasion and Energy Shield (rune)
--------
103% increased Armour
+256 to Armour (desecrated)
+32 to [Attributes|Strength]
--------
Corrupted
";

    #[test]
    fn parses_advanced_rare() {
        let item = parse(RARE_ADVANCED).unwrap();
        assert_eq!(item.class.as_deref(), Some("Amulets"));
        assert_eq!(item.rarity, Rarity::Rare);
        assert_eq!(item.name.as_deref(), Some("Grim Charm"));
        assert_eq!(item.type_line, "Gold Amulet");
        assert_eq!(item.item_level, Some(81));
        assert!(!item.has_local_props);
        let mods: Vec<(&str, ModKind)> = item.mods.iter().map(|m| (m.text.as_str(), m.kind)).collect();
        assert_eq!(
            mods,
            vec![
                ("Allocates Cooked", ModKind::Enchant),
                ("18% increased Rarity of Items found", ModKind::Implicit),
                ("+90 to maximum Mana", ModKind::Explicit),
                ("+37% to Cold Resistance", ModKind::Fractured),
                ("48% reduced Duration of Bleeding on You", ModKind::Explicit),
            ]
        );
    }

    #[test]
    fn parses_plain_armour() {
        let item = parse(ARMOUR_PLAIN).unwrap();
        assert!(item.corrupted);
        assert!(item.has_local_props);
        let mods: Vec<(&str, ModKind)> = item.mods.iter().map(|m| (m.text.as_str(), m.kind)).collect();
        assert_eq!(
            mods,
            vec![
                ("54% increased Armour, Evasion and Energy Shield", ModKind::Rune),
                ("103% increased Armour", ModKind::Explicit),
                ("+256 to Armour", ModKind::Desecrated),
                ("+32 to Strength", ModKind::Explicit),
            ]
        );
    }

    #[test]
    fn parses_magic_currency_gem_and_unidentified() {
        let magic = parse("Item Class: Two Hand Maces\nRarity: Magic\nCrackling Temple Maul of the Brute\n--------\nItem Level: 32\n--------\nAdds 1(1-4) to 50(46-66) Lightning Damage\n").unwrap();
        assert_eq!(magic.name, None);
        assert_eq!(magic.type_line, "Crackling Temple Maul of the Brute");
        assert_eq!(magic.mods[0].text, "Adds 1 to 50 Lightning Damage");

        let stack = parse("Item Class: Stackable Currency\nRarity: Currency\nExalted Orb\n--------\nStack Size: 12/20\n--------\nAugments a Rare item with a new random modifier\n").unwrap();
        assert_eq!(stack.stack_size, Some(12));

        let gem = parse("Rarity: Gem\nMirage Archer\n--------\nBuff, Persistent\nLevel: 14\n--------\nRequires: Level 58\n").unwrap();
        assert_eq!(gem.class, None);
        assert_eq!(gem.gem_level, Some(14));

        let unid = parse("Item Class: Boots\nRarity: Rare\nDunerunner Sandals\n--------\nEnergy Shield: 58\n--------\nItem Level: 68\n--------\nUnidentified\n").unwrap();
        assert!(unid.unidentified);
        assert_eq!(unid.type_line, "Dunerunner Sandals");
        assert!(unid.mods.is_empty());
    }

    #[test]
    fn rejects_non_item_text() {
        assert_eq!(parse("hello world"), Err(ParseError::NotAnItem));
        assert_eq!(parse(""), Err(ParseError::NotAnItem));
    }
}
