//! Bundled fonts. All are SIL Open Font License (licences next to the files
//! in `assets/fonts/`), Latin subsets from Fontsource. Text outside Latin
//! falls back to egui's default fonts.

use std::sync::Arc;

use eframe::egui::{FontData, FontDefinitions, FontFamily, FontTweak};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum FontChoice {
    /// egui's built-in Ubuntu Light.
    #[default]
    Default,
    /// egui's built-in Hack (monospace).
    Hack,
    IbmPlexSans,
    IbmPlexMono,
    Cinzel,
    EbGaramond,
    Nunito,
    NunitoExtraBold,
    PirataOne,
    AlegreyaSans,
    ImFellEnglish,
    Alegreya,
}

impl FontChoice {
    pub const ALL: [FontChoice; 12] = [
        FontChoice::Default,
        FontChoice::Hack,
        FontChoice::IbmPlexSans,
        FontChoice::IbmPlexMono,
        FontChoice::Cinzel,
        FontChoice::EbGaramond,
        FontChoice::Nunito,
        FontChoice::NunitoExtraBold,
        FontChoice::PirataOne,
        FontChoice::AlegreyaSans,
        FontChoice::ImFellEnglish,
        FontChoice::Alegreya,
    ];

    pub fn label(self) -> &'static str {
        match self {
            FontChoice::Default => "Ubuntu Light (built in)",
            FontChoice::Hack => "Hack (built in, mono)",
            FontChoice::IbmPlexSans => "IBM Plex Sans",
            FontChoice::IbmPlexMono => "IBM Plex Mono",
            FontChoice::Cinzel => "Cinzel",
            FontChoice::EbGaramond => "EB Garamond",
            FontChoice::Nunito => "Nunito",
            FontChoice::NunitoExtraBold => "Nunito ExtraBold",
            FontChoice::PirataOne => "Pirata One",
            FontChoice::AlegreyaSans => "Alegreya Sans",
            FontChoice::ImFellEnglish => "IM Fell English",
            FontChoice::Alegreya => "Alegreya",
        }
    }

    /// The key in `FontDefinitions::font_data`.
    fn key(self) -> &'static str {
        match self {
            FontChoice::Default => "Ubuntu-Light",
            FontChoice::Hack => "Hack",
            FontChoice::IbmPlexSans => "IBMPlexSans",
            FontChoice::IbmPlexMono => "IBMPlexMono",
            FontChoice::Cinzel => "Cinzel",
            FontChoice::EbGaramond => "EBGaramond",
            FontChoice::Nunito => "Nunito",
            FontChoice::NunitoExtraBold => "NunitoExtraBold",
            FontChoice::PirataOne => "PirataOne",
            FontChoice::AlegreyaSans => "AlegreyaSans",
            FontChoice::ImFellEnglish => "IMFellEnglish",
            FontChoice::Alegreya => "Alegreya",
        }
    }

    /// `None` for egui's built-ins, which are already registered.
    fn bytes(self) -> Option<&'static [u8]> {
        Some(match self {
            FontChoice::Default | FontChoice::Hack => return None,
            FontChoice::IbmPlexSans => include_bytes!("../../assets/fonts/IBMPlexSans-Regular.ttf"),
            FontChoice::IbmPlexMono => include_bytes!("../../assets/fonts/IBMPlexMono-Regular.ttf"),
            FontChoice::Cinzel => include_bytes!("../../assets/fonts/Cinzel-SemiBold.ttf"),
            FontChoice::EbGaramond => include_bytes!("../../assets/fonts/EBGaramond-Regular.ttf"),
            FontChoice::Nunito => include_bytes!("../../assets/fonts/Nunito-Regular.ttf"),
            FontChoice::NunitoExtraBold => include_bytes!("../../assets/fonts/Nunito-ExtraBold.ttf"),
            FontChoice::PirataOne => include_bytes!("../../assets/fonts/PirataOne-Regular.ttf"),
            FontChoice::AlegreyaSans => include_bytes!("../../assets/fonts/AlegreyaSans-Regular.ttf"),
            FontChoice::ImFellEnglish => include_bytes!("../../assets/fonts/IMFellEnglish-Regular.ttf"),
            FontChoice::Alegreya => include_bytes!("../../assets/fonts/Alegreya-Regular.ttf"),
        })
    }

    /// Evens out apparent size: old-style serifs have small x-heights.
    fn scale(self) -> f32 {
        match self {
            FontChoice::EbGaramond => 1.16,
            FontChoice::ImFellEnglish => 1.1,
            FontChoice::Alegreya | FontChoice::AlegreyaSans => 1.08,
            FontChoice::PirataOne => 1.1,
            _ => 1.0,
        }
    }

    /// A family holding just this font (plus fallbacks), so text can be
    /// drawn in it whatever the theme, e.g. in font pickers and theme cards.
    pub fn family(self) -> FontFamily {
        FontFamily::Name(format!("font:{}", self.key()).into())
    }
}

/// (font, licence text) for every bundled font, for the credits screen.
/// The OFL asks for the licence to travel with the fonts; they're compiled
/// into the binary, so the licences are too.
pub const LICENCES: [(&str, &str); 9] = [
    ("IBM Plex Sans", include_str!("../../assets/fonts/IBMPlexSans-OFL.txt")),
    ("IBM Plex Mono", include_str!("../../assets/fonts/IBMPlexMono-OFL.txt")),
    ("Cinzel", include_str!("../../assets/fonts/Cinzel-OFL.txt")),
    ("EB Garamond", include_str!("../../assets/fonts/EBGaramond-OFL.txt")),
    ("Nunito", include_str!("../../assets/fonts/Nunito-OFL.txt")),
    ("Pirata One", include_str!("../../assets/fonts/PirataOne-OFL.txt")),
    ("Alegreya Sans", include_str!("../../assets/fonts/AlegreyaSans-OFL.txt")),
    ("IM Fell English", include_str!("../../assets/fonts/IMFellEnglish-OFL.txt")),
    ("Alegreya", include_str!("../../assets/fonts/Alegreya-OFL.txt")),
];

/// The family `TextStyle::Heading` uses.
pub fn heading_family() -> FontFamily {
    FontFamily::Name("heading".into())
}

/// egui's defaults plus every bundled font, with the proportional,
/// monospace and heading families led by the chosen fonts.
pub fn definitions(body: FontChoice, heading: FontChoice, mono: FontChoice) -> FontDefinitions {
    let mut defs = FontDefinitions::default();
    for f in FontChoice::ALL {
        if let Some(bytes) = f.bytes() {
            let data = FontData::from_static(bytes).tweak(FontTweak {
                scale: f.scale(),
                ..Default::default()
            });
            defs.font_data.insert(f.key().to_owned(), Arc::new(data));
        }
    }
    let fallback_prop = defs.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    let fallback_mono = defs.families.get(&FontFamily::Monospace).cloned().unwrap_or_default();
    let led_by = |first: FontChoice, rest: &[String]| {
        let mut v = vec![first.key().to_owned()];
        v.extend(rest.iter().filter(|k| *k != first.key()).cloned());
        v
    };
    defs.families.insert(FontFamily::Proportional, led_by(body, &fallback_prop));
    defs.families.insert(FontFamily::Monospace, led_by(mono, &fallback_mono));
    defs.families.insert(heading_family(), led_by(heading, &fallback_prop));
    for f in FontChoice::ALL {
        defs.families.insert(f.family(), led_by(f, &fallback_prop));
    }
    defs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_fonts_parse() {
        for f in FontChoice::ALL {
            if let Some(bytes) = f.bytes() {
                assert!(bytes.len() > 10_000, "{f:?} looks empty");
                // TrueType magic.
                assert_eq!(&bytes[..4], &[0, 1, 0, 0], "{f:?} isn't a TTF");
            }
        }
        let defs = definitions(FontChoice::EbGaramond, FontChoice::Cinzel, FontChoice::Hack);
        assert_eq!(defs.families[&FontFamily::Proportional][0], "EBGaramond");
        assert_eq!(defs.families[&heading_family()][0], "Cinzel");
        assert_eq!(defs.families[&FontFamily::Monospace][0], "Hack");
        // Fallbacks keep non-Latin text and icons working.
        assert!(defs.families[&FontFamily::Proportional].contains(&"Ubuntu-Light".to_owned()));
    }
}
