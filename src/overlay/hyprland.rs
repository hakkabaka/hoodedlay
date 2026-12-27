//! Hyprland support with no user setup: the overlay registers its own window
//! rule over Hyprland's IPC (through `hyprctl`), so it floats, shows on every
//! workspace and over the fullscreen game, never takes keyboard focus, and
//! isn't blurred, shadowed or bordered.
//!
//! Focus mode lifts the no-focus part for a while (see [`set_focus_mode`]).
//!
//! The rule lives only in the running compositor; nothing is written to the
//! user's config. A config reload drops runtime rules, so it's registered
//! again whenever Hyprland reports `configreloaded`.

use std::io::{BufRead, BufReader};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, Mutex};

use super::TITLE;

/// Hyprland 0.53+ (Lua config).
const LUA_RULE: &str = r#"hl.window_rule({
    name = "hoodedlay-overlay",
    match = { class = "^hoodedlay$", title = "^hoodedlay overlay$" },
    float = true, pin = true,
    no_initial_focus = true, no_focus = true,
    no_blur = true, no_shadow = true, no_dim = true, no_anim = true,
    border_size = 0, rounding = 0, decorate = false,
})"#;

/// Older Hyprland (hyprlang config).
const LEGACY_RULES: &[&str] = &[
    "float", "pin", "noinitialfocus", "nofocus", "noblur", "noshadow", "nodim", "noanim", "noborder", "rounding 0",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    NotHyprland,
    Applied,
    Failed(String),
}

/// Registers the rule if this is a Hyprland session. Call before the
/// overlay window opens: rules like `no_initial_focus` only act on new
/// windows. Returns the status, kept up to date by a watcher thread.
pub fn setup() -> Arc<Mutex<Status>> {
    let status = Arc::new(Mutex::new(Status::NotHyprland));
    let Some(sig) = std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE") else {
        return status;
    };
    *status.lock().unwrap() = apply();
    if let Some(dir) = runtime_dir() {
        let path = dir.join("hypr").join(sig).join(".socket2.sock");
        let status = status.clone();
        std::thread::Builder::new()
            .name("hyprland-events".into())
            .spawn(move || watch_reloads(&path, &status))
            .ok();
    }
    status
}

fn apply() -> Status {
    match hyprctl(&["eval", LUA_RULE]) {
        Ok(out) if !out.starts_with("error") && !out.contains("unknown request") => Status::Applied,
        Ok(out) if out.contains("unknown request") => apply_legacy(),
        Ok(out) => Status::Failed(out),
        Err(e) => Status::Failed(e),
    }
}

fn apply_legacy() -> Status {
    let batch: Vec<String> = LEGACY_RULES
        .iter()
        .map(|r| format!("keyword windowrule {r}, title:^({TITLE})$"))
        .collect();
    match hyprctl(&["--batch", &batch.join(" ; ")]) {
        Ok(out) if !out.to_ascii_lowercase().contains("invalid") && !out.contains("error") => Status::Applied,
        Ok(out) => Status::Failed(out),
        Err(e) => Status::Failed(e),
    }
}

/// Focus mode: let the overlay take focus and focus it, or put things back
/// and focus the window that had focus before (normally the game). Runs on
/// a background thread, since each step starts `hyprctl`.
pub fn set_focus_mode(on: bool, previous: Arc<Mutex<Option<String>>>) {
    std::thread::spawn(move || {
        let overlay = format!("title:^({TITLE})$");
        let result = if on {
            *previous.lock().unwrap_or_else(|p| p.into_inner()) = active_window();
            set_no_focus(&overlay, false).and_then(|()| focus(&overlay))
        } else {
            let back = previous.lock().unwrap_or_else(|p| p.into_inner()).take();
            set_no_focus(&overlay, true).and_then(|()| match back {
                Some(addr) => focus(&format!("address:{addr}")),
                None => Ok(()),
            })
        };
        if let Err(e) = result {
            eprintln!("hoodedlay: Hyprland focus mode: {e}");
        }
    });
}

fn active_window() -> Option<String> {
    let json = hyprctl(&["-j", "activewindow"]).ok()?;
    let v: serde_json::Value = serde_json::from_str(&json).ok()?;
    let addr = v.get("address")?.as_str()?;
    (!addr.is_empty()).then(|| addr.to_owned())
}

fn set_no_focus(window: &str, no_focus: bool) -> Result<(), String> {
    let value = if no_focus { "1" } else { "0" };
    let lua = format!(
        r#"hl.dispatch(hl.dsp.window.set_prop({{ prop = "no_focus", value = "{value}", window = "{window}" }}))"#
    );
    lua_or_legacy(&lua, &["setprop", window, "nofocus", value])
}

fn focus(window: &str) -> Result<(), String> {
    let lua = format!(r#"hl.dispatch(hl.dsp.focus({{ window = "{window}" }}))"#);
    lua_or_legacy(&lua, &["dispatch", "focuswindow", window])
}

/// Lua on Hyprland 0.53+, else the older hyprctl command.
fn lua_or_legacy(lua: &str, legacy: &[&str]) -> Result<(), String> {
    let out = hyprctl(&["eval", lua])?;
    let out = if out.contains("unknown request") { hyprctl(legacy)? } else { out };
    if out.starts_with("error") || out.to_ascii_lowercase().contains("invalid") {
        Err(out)
    } else {
        Ok(())
    }
}

fn hyprctl(args: &[&str]) -> Result<String, String> {
    let out = Command::new("hyprctl")
        .args(args)
        .output()
        .map_err(|e| format!("couldn't run hyprctl: {e}"))?;
    let text = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    if out.status.success() || !text.is_empty() {
        Ok(text)
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_owned())
    }
}

fn runtime_dir() -> Option<PathBuf> {
    std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from)
}

/// Hyprland's event socket sends one `event>>data` line per event.
fn watch_reloads(path: &std::path::Path, status: &Mutex<Status>) {
    let Ok(stream) = UnixStream::connect(path) else { return };
    for line in BufReader::new(stream).lines() {
        let Ok(line) = line else { return };
        if is_reload(&line) {
            *status.lock().unwrap_or_else(|p| p.into_inner()) = apply();
        }
    }
}

fn is_reload(line: &str) -> bool {
    line.split_once(">>").map_or(line, |(event, _)| event) == "configreloaded"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reload_events() {
        assert!(is_reload("configreloaded>>"));
        assert!(!is_reload("openwindow>>abc,5,hoodedlay,hoodedlay overlay"));
        assert!(!is_reload("activewindow>>configreloaded,x"));
    }

    #[test]
    fn rules_match_the_overlay_title() {
        assert!(LUA_RULE.contains(&format!("^{TITLE}$")));
    }
}
