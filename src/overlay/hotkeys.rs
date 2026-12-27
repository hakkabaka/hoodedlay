//! System-wide hotkeys, so the overlay reacts while the game has focus.
//! X11 key grabs on Linux (XWayland), `RegisterHotKey` on Windows, both via
//! `global-hotkey`.
//!
//! Each press maps to one [`Action`]; key repeat is off, so holding a key
//! still gives one action (GGG: one keypress, at most one server request).
//! Price check fires when its key is released: while a grabbed key is held,
//! X11 sends the keyboard to us, so the Ctrl+C it sends wouldn't reach the
//! game.

use std::sync::mpsc::{self, Receiver};

use global_hotkey::hotkey::HotKey;
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    PriceCheck,
    ToggleRuns,
    HidePanels,
    FocusMode,
}

impl Action {
    pub const ALL: [Action; 4] = [
        Action::PriceCheck,
        Action::ToggleRuns,
        Action::HidePanels,
        Action::FocusMode,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Action::PriceCheck => "Price check",
            Action::ToggleRuns => "Show or hide the run timer",
            Action::HidePanels => "Hide all panels",
            Action::FocusMode => "Focus mode (click, move, resize)",
        }
    }
}

pub struct Hotkeys {
    /// Must stay on the thread that made it: on Windows it owns a hidden
    /// window on the UI thread's message loop.
    manager: GlobalHotKeyManager,
    rx: Receiver<(u32, HotKeyState)>,
    /// What was asked for, to re-register only on change.
    wanted: [String; 4],
    bound: Vec<(HotKey, Action)>,
    errors: Vec<(Action, String)>,
}

impl Hotkeys {
    /// `wake` is called on every press and release, from the hotkey thread.
    pub fn new(wake: impl Fn() + Send + Sync + 'static) -> Result<Self, String> {
        let manager =
            GlobalHotKeyManager::new().map_err(|e| format!("global hotkeys unavailable: {e}"))?;
        let (tx, rx) = mpsc::channel();
        GlobalHotKeyEvent::set_event_handler(Some(move |e: GlobalHotKeyEvent| {
            let _ = tx.send((e.id(), e.state()));
            wake();
        }));
        Ok(Self {
            manager,
            rx,
            wanted: Default::default(),
            bound: Vec::new(),
            errors: Vec::new(),
        })
    }

    /// Re-registers if the keys changed. Order follows [`Action::ALL`].
    pub fn set(&mut self, keys: [&str; 4]) {
        if self.wanted.iter().map(String::as_str).eq(keys) {
            return;
        }
        self.wanted = keys.map(str::to_owned);
        for (hk, _) in self.bound.drain(..) {
            let _ = self.manager.unregister(hk);
        }
        self.errors.clear();
        for (action, key) in Action::ALL.into_iter().zip(keys) {
            let hk = match parse(key) {
                Ok(Some(hk)) => hk,
                Ok(None) => continue,
                Err(e) => {
                    self.errors.push((action, e));
                    continue;
                }
            };
            if let Some((_, other)) = self.bound.iter().find(|(b, _)| *b == hk) {
                self.errors.push((
                    action,
                    format!("already used for {}", other.label().to_lowercase()),
                ));
                continue;
            }
            match self.manager.register(hk) {
                Ok(()) => self.bound.push((hk, action)),
                Err(e) => self
                    .errors
                    .push((action, format!("couldn't register {key}: {e}"))),
            }
        }
    }

    /// Actions since the last call: price check on release, the rest on press.
    pub fn poll(&self) -> Vec<Action> {
        self.rx
            .try_iter()
            .filter_map(|(id, state)| {
                let action = self.bound.iter().find(|(hk, _)| hk.id() == id)?.1;
                let fires_on = match action {
                    Action::PriceCheck => HotKeyState::Released,
                    _ => HotKeyState::Pressed,
                };
                (state == fires_on).then_some(action)
            })
            .collect()
    }

    pub fn error(&self, action: Action) -> Option<&str> {
        self.errors
            .iter()
            .find(|(a, _)| *a == action)
            .map(|(_, e)| e.as_str())
    }
}

impl Drop for Hotkeys {
    fn drop(&mut self) {
        for (hk, _) in &self.bound {
            let _ = self.manager.unregister(*hk);
        }
    }
}

/// `""` is unbound. A bare key with no modifier is refused: it would be
/// taken from the game for as long as the app runs.
pub fn parse(key: &str) -> Result<Option<HotKey>, String> {
    let key = key.trim();
    if key.is_empty() {
        return Ok(None);
    }
    let hk: HotKey = key.parse().map_err(|e| format!("{e}"))?;
    if hk.mods.is_empty() && !is_function_key(&hk) {
        return Err(
            "add Ctrl, Alt or Shift, or use an F key: a bare key would stop working in game".into(),
        );
    }
    Ok(Some(hk))
}

fn is_function_key(hk: &HotKey) -> bool {
    let name = format!("{:?}", hk.key);
    name.strip_prefix('F')
        .is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_hotkeys() {
        assert!(parse("").unwrap().is_none());
        assert!(parse("Ctrl+D").unwrap().is_some());
        assert!(parse("ctrl+shift+r").unwrap().is_some());
        assert!(parse("F7").unwrap().is_some());
        assert!(parse("D").is_err());
        assert!(parse("Ctrl+").is_err());
        assert!(parse("Ctrl+Nope").is_err());
        assert_eq!(parse("Ctrl+D").unwrap(), parse("control+d").unwrap());
    }
}
