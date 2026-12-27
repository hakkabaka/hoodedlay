//! System-wide hotkeys, so the overlay reacts while the game has focus.
//! X11 key grabs on Linux (XWayland), `RegisterHotKey` on Windows, both via
//! `global-hotkey`.
//!
//! Each press maps to one [`Action`]; key repeat is off, so holding a key
//! still gives one action (GGG: one keypress, at most one server request).
//! Price check fires when its key is released: while a grabbed key is held,
//! X11 sends the keyboard to us, so the Ctrl+C it sends wouldn't reach the
//! game.

use std::sync::{Arc, Mutex};

use global_hotkey::hotkey::{Code, HotKey, Modifiers};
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
    events: Events,
    /// What was asked for, to re-register only on change.
    wanted: [String; 4],
    errors: Vec<(Action, String)>,
}

impl Hotkeys {
    /// Only wake the viewport for the edge that fires an action.
    pub fn new(wake: impl Fn() + Send + Sync + 'static) -> Result<Self, String> {
        let manager =
            GlobalHotKeyManager::new().map_err(|e| format!("global hotkeys unavailable: {e}"))?;
        let events = Events::default();
        let queue = events.clone();
        GlobalHotKeyEvent::set_event_handler(Some(move |e: GlobalHotKeyEvent| {
            if queue.push(e.id(), e.state()) {
                wake();
            }
        }));
        Ok(Self {
            manager,
            events,
            wanted: Default::default(),
            errors: Vec::new(),
        })
    }

    /// Re-registers if the keys changed. Order follows [`Action::ALL`].
    pub fn set(&mut self, keys: [&str; 4]) {
        if self.wanted.iter().map(String::as_str).eq(keys) {
            return;
        }
        self.wanted = keys.map(str::to_owned);
        // Native registration may call back into the event handler.
        // Never hold the queue lock across platform calls.
        let old = std::mem::take(&mut *self.events.0.lock().unwrap());
        for (hk, _) in old.bound {
            let _ = self.manager.unregister(hk);
        }
        let mut bound: Vec<(HotKey, Action)> = Vec::new();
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
            if let Some((_, other)) = bound.iter().find(|(b, _)| *b == hk) {
                self.errors.push((
                    action,
                    format!("already used for {}", other.label().to_lowercase()),
                ));
                continue;
            }
            match self.manager.register(hk) {
                Ok(()) => bound.push((hk, action)),
                Err(e) => self
                    .errors
                    .push((action, format!("couldn't register {key}: {e}"))),
            }
        }
        self.events.0.lock().unwrap().bound = bound;
    }

    /// Share only the event queue and current bindings with the viewport.
    /// The native manager must remain on the main event loop.
    pub fn events(&self) -> Events {
        self.events.clone()
    }

    pub fn error(&self, action: Action) -> Option<&str> {
        self.errors
            .iter()
            .find(|(a, _)| *a == action)
            .map(|(_, e)| e.as_str())
    }
}

#[derive(Clone, Default)]
pub struct Events(Arc<Mutex<Queue>>);

#[derive(Default)]
struct Queue {
    bound: Vec<(HotKey, Action)>,
    pending: Vec<Action>,
}

impl Events {
    fn push(&self, id: u32, state: HotKeyState) -> bool {
        let mut queue = self.0.lock().unwrap();
        let Some(&(_, action)) = queue.bound.iter().find(|(hk, _)| hk.id() == id) else {
            return false;
        };
        let fires_on = match action {
            Action::PriceCheck => HotKeyState::Released,
            _ => HotKeyState::Pressed,
        };
        if state != fires_on {
            return false;
        }
        queue.pending.push(action);
        true
    }

    pub fn poll(&self) -> Vec<Action> {
        std::mem::take(&mut self.0.lock().unwrap().pending)
    }
}

impl Drop for Hotkeys {
    fn drop(&mut self) {
        let old = std::mem::take(&mut *self.events.0.lock().unwrap());
        for (hk, _) in old.bound {
            let _ = self.manager.unregister(hk);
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
    // A global grab would swallow normal copies and intercept our own
    // price-check keystroke, potentially triggering another action.
    if hk.key == Code::KeyC && hk.mods == Modifiers::CONTROL {
        return Err("Ctrl+C is reserved for copying items. Choose another shortcut.".into());
    }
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
    fn viewport_consumes_each_action_once() {
        let focus = parse("Ctrl+Shift+E").unwrap().unwrap();
        let price = parse("Ctrl+D").unwrap().unwrap();
        let events = Events::default();
        events.0.lock().unwrap().bound =
            vec![(focus, Action::FocusMode), (price, Action::PriceCheck)];
        assert!(events.push(focus.id(), HotKeyState::Pressed));
        assert!(!events.push(focus.id(), HotKeyState::Released));
        assert!(!events.push(price.id(), HotKeyState::Pressed));
        assert!(events.push(price.id(), HotKeyState::Released));
        assert_eq!(events.poll(), [Action::FocusMode, Action::PriceCheck]);
        assert!(events.poll().is_empty());
    }

    #[test]
    fn copy_shortcut_is_reserved_for_the_game() {
        for key in ["Ctrl+C", "control+c", "CTRL+KeyC"] {
            assert!(parse(key).unwrap_err().contains("reserved"));
        }
        assert!(parse("Ctrl+Shift+C").unwrap().is_some());
    }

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
