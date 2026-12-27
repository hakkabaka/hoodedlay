//! Hyprland support with no user setup: the overlay registers its own window
//! rule over Hyprland's IPC socket, so it floats, stays above the fullscreen
//! game, never takes keyboard focus, and isn't blurred, shadowed or bordered.
//!
//! Hyprland ignores the position an XWayland window asks for: a new floating
//! window opens centred on the focused monitor, and a pinned one follows
//! workspace switches. So a placement worker ([`Session::nudge`]) keeps the
//! overlay on the game's workspace and exactly over it, in Hyprland's own
//! layout coordinates. It runs on window events and on game window moves.
//!
//! Focus mode lifts the no-focus part for a while (see [`focus_worker`]).
//!
//! The rule lives only in the running compositor; nothing is written to the
//! user's config. A config reload drops runtime rules, so it's registered
//! again whenever Hyprland reports `configreloaded`.

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::Deserialize;

use super::TITLE;
use super::game_window;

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

const OVERLAY_CLASS: &str = "hoodedlay";
const RECHECK: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    NotHyprland,
    Applied,
    Failed(String),
}

/// The overlay's link to Hyprland. Cheap to clone.
#[derive(Clone)]
pub struct Session {
    status: Arc<Mutex<Status>>,
    /// Wakes the placement worker; `None` outside Hyprland.
    place: Option<Sender<()>>,
    /// Off while the user set a custom screen area.
    follow: Arc<AtomicBool>,
}

impl Session {
    pub fn none() -> Self {
        Self {
            status: Arc::new(Mutex::new(Status::NotHyprland)),
            place: None,
            follow: Arc::new(AtomicBool::new(true)),
        }
    }

    pub fn status(&self) -> Status {
        self.status.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }

    /// Hyprland, not the overlay's builder, decides where the window goes.
    pub fn places_overlay(&self) -> bool {
        self.place.is_some() && self.follow.load(Ordering::Relaxed)
    }

    /// Asks the worker to check the overlay's place soon. Never blocks.
    pub fn nudge(&self) {
        if let Some(tx) = &self.place {
            let _ = tx.send(());
        }
    }

    /// Follow the game window (the default), or leave placement to the
    /// custom screen area.
    pub fn set_follow(&self, follow: bool) {
        if self.follow.swap(follow, Ordering::Relaxed) != follow && follow {
            self.nudge();
        }
    }
}

/// Registers the rule if this is a Hyprland session and starts the
/// placement and event workers. Call before the overlay window opens: rules
/// like `no_initial_focus` only act on new windows.
pub fn setup() -> Session {
    let mut session = Session::none();
    if socket_dir().is_none() {
        return session;
    }
    *session.status.lock().unwrap() = apply();
    let (tx, rx) = std::sync::mpsc::channel();
    session.place = Some(tx.clone());
    let follow = session.follow.clone();
    std::thread::Builder::new()
        .name("hyprland-place".into())
        .spawn(move || place_worker(&rx, &follow))
        .ok();
    if let Some(dir) = socket_dir() {
        let path = dir.join(".socket2.sock");
        let status = session.status.clone();
        std::thread::Builder::new()
            .name("hyprland-events".into())
            .spawn(move || watch_events(&path, &status, &tx))
            .ok();
    }
    session.nudge();
    session
}

fn apply() -> Status {
    match request(&format!("eval {LUA_RULE}")) {
        Ok(out) if out.contains("unknown request") => apply_legacy(),
        Ok(out) if !out.starts_with("error") => Status::Applied,
        Ok(out) => Status::Failed(out),
        Err(e) => Status::Failed(e),
    }
}

fn apply_legacy() -> Status {
    let batch: Vec<String> = LEGACY_RULES
        .iter()
        .map(|r| format!("keyword windowrule {r}, title:^({TITLE})$"))
        .collect();
    match request(&format!("[[BATCH]]{}", batch.join(";"))) {
        Ok(out) if !out.to_ascii_lowercase().contains("invalid") && !out.contains("error") => Status::Applied,
        Ok(out) => Status::Failed(out),
        Err(e) => Status::Failed(e),
    }
}

/// Keep compositor calls off the UI thread and in input order. In particular,
/// a delayed enter must never steal focus after the player pressed Escape.
pub fn focus_worker() -> Sender<bool> {
    let (tx, rx) = std::sync::mpsc::channel::<bool>();
    std::thread::spawn(move || {
        let overlay = format!("title:^({TITLE})$");
        let mut previous = None;
        for on in rx {
            let result = if on {
                previous = active_window();
                set_no_focus(&overlay, false).and_then(|()| focus(&overlay))
            } else {
                set_no_focus(&overlay, true).and_then(|()| match previous.take() {
                    Some(addr) => focus(&format!("address:{addr}")),
                    None => Ok(()),
                })
            };
            if let Err(e) = result {
                eprintln!("hoodedlay: Hyprland focus mode: {e}");
            }
        }
    });
    tx
}

fn active_window() -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(&request("j/activewindow").ok()?).ok()?;
    let addr = v.get("address")?.as_str()?;
    (!addr.is_empty()).then(|| addr.to_owned())
}

fn set_no_focus(window: &str, no_focus: bool) -> Result<(), String> {
    let value = if no_focus { "1" } else { "0" };
    let lua = format!(
        r#"hl.dispatch(hl.dsp.window.set_prop({{ prop = "no_focus", value = "{value}", window = "{window}" }}))"#
    );
    lua_or_legacy(&lua, &format!("setprop {window} nofocus {value}"))
}

fn focus(window: &str) -> Result<(), String> {
    let lua = format!(r#"hl.dispatch(hl.dsp.focus({{ window = "{window}" }}))"#);
    lua_or_legacy(&lua, &format!("dispatch focuswindow {window}"))
}

/// Lua on Hyprland 0.53+, else the older command.
fn lua_or_legacy(lua: &str, legacy: &str) -> Result<(), String> {
    let out = request(&format!("eval {lua}"))?;
    let out = if out.contains("unknown request") { request(legacy)? } else { out };
    if out.starts_with("error") || out.to_ascii_lowercase().contains("invalid") {
        Err(out)
    } else {
        Ok(())
    }
}

// ---- Placement ----

#[derive(Debug, Clone, Deserialize)]
struct Client {
    address: String,
    #[serde(default)]
    class: String,
    #[serde(default)]
    title: String,
    at: [i32; 2],
    size: [i32; 2],
    workspace: Workspace,
    #[serde(default = "yes")]
    mapped: bool,
    #[serde(default)]
    hidden: bool,
    #[serde(default)]
    monitor: i64,
}

#[derive(Debug, Clone, Deserialize)]
struct Workspace {
    id: i64,
    #[serde(default)]
    name: String,
}

#[derive(Debug, Clone, Deserialize)]
struct Monitor {
    id: i64,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    scale: f32,
    #[serde(default)]
    transform: i32,
    #[serde(rename = "activeWorkspace")]
    active_workspace: Workspace,
}

fn yes() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Step {
    Workspace(String),
    Resize(i32, i32),
    Move(i32, i32),
}

/// Where the overlay should be: over the game, else over the companion
/// window's monitor. Steps are in Hyprland's layout coordinates.
fn plan(clients: &[Client], monitors: &[Monitor]) -> Vec<Step> {
    let live = |c: &&Client| c.mapped && !c.hidden;
    let Some(overlay) = clients.iter().filter(live).find(|c| c.class == OVERLAY_CLASS && c.title == TITLE) else {
        return Vec::new();
    };
    let game = clients.iter().filter(live).find(|c| c.class == game_window::STEAM_CLASS).or_else(|| {
        clients.iter().filter(live).find(|c| c.title == game_window::TITLE && c.class != OVERLAY_CLASS)
    });
    let (workspace, at, size) = if let Some(g) = game {
        (&g.workspace, g.at, g.size)
    } else {
        let companion = clients.iter().filter(live).find(|c| c.class == OVERLAY_CLASS && c.title != TITLE);
        let monitor = companion.map_or(overlay.monitor, |c| c.monitor);
        let Some(m) = monitors.iter().find(|m| m.id == monitor) else { return Vec::new() };
        let (w, h) = if m.transform % 2 == 1 { (m.height, m.width) } else { (m.width, m.height) };
        let scale = if m.scale > 0.0 { m.scale } else { 1.0 };
        let size = [(w as f32 / scale).round() as i32, (h as f32 / scale).round() as i32];
        (&m.active_workspace, [m.x, m.y], size)
    };
    let mut steps = Vec::new();
    if overlay.workspace.id != workspace.id {
        let target = if workspace.id < 0 { workspace.name.clone() } else { workspace.id.to_string() };
        steps.push(Step::Workspace(target));
    }
    if overlay.size != size {
        steps.push(Step::Resize(size[0], size[1]));
    }
    if overlay.at != at || !steps.is_empty() {
        steps.push(Step::Move(at[0], at[1]));
    }
    steps
}

fn place_worker(rx: &Receiver<()>, follow: &AtomicBool) {
    use std::sync::mpsc::RecvTimeoutError;
    loop {
        // Hyprland reports no event for a plain resize, so check now and
        // then too: two socket queries, no change most of the time.
        match rx.recv_timeout(RECHECK) {
            Ok(()) => {
                // Window events come in bursts: let them settle, act once.
                std::thread::sleep(Duration::from_millis(40));
                while rx.try_recv().is_ok() {}
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        if !follow.load(Ordering::Relaxed) {
            continue;
        }
        if let Err(e) = place_once() {
            eprintln!("hoodedlay: Hyprland placement: {e}");
        }
    }
}

fn place_once() -> Result<(), String> {
    let clients: Vec<Client> = serde_json::from_str(&request("j/clients")?).map_err(|e| e.to_string())?;
    let monitors: Vec<Monitor> = serde_json::from_str(&request("j/monitors")?).map_err(|e| e.to_string())?;
    let steps = plan(&clients, &monitors);
    let Some(overlay) = clients.iter().find(|c| c.class == OVERLAY_CLASS && c.title == TITLE) else {
        return Ok(());
    };
    let window = format!("address:{}", overlay.address);
    for step in steps {
        let (lua, legacy) = match step {
            Step::Workspace(ws) => (
                format!(r#"hl.dispatch(hl.dsp.window.move({{ workspace = "{ws}", follow = false, window = "{window}" }}))"#),
                format!("dispatch movetoworkspacesilent {ws},{window}"),
            ),
            Step::Resize(w, h) => (
                format!(r#"hl.dispatch(hl.dsp.window.resize({{ x = {w}, y = {h}, relative = false, window = "{window}" }}))"#),
                format!("dispatch resizewindowpixel exact {w} {h},{window}"),
            ),
            Step::Move(x, y) => (
                format!(r#"hl.dispatch(hl.dsp.window.move({{ x = {x}, y = {y}, relative = false, window = "{window}" }}))"#),
                format!("dispatch movewindowpixel exact {x} {y},{window}"),
            ),
        };
        lua_or_legacy(&lua, &legacy)?;
    }
    Ok(())
}

// ---- IPC ----

fn socket_dir() -> Option<PathBuf> {
    let sig = std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE")?;
    let dir = PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR")?).join("hypr").join(sig);
    dir.join(".socket.sock").exists().then_some(dir)
}

/// One request on Hyprland's command socket, like `hyprctl` sends: `j/clients`,
/// `eval <lua>`, `dispatch …`. Much cheaper than starting `hyprctl`.
fn request(cmd: &str) -> Result<String, String> {
    let path = socket_dir().ok_or("not a Hyprland session")?.join(".socket.sock");
    let mut stream = UnixStream::connect(&path).map_err(|e| format!("Hyprland socket: {e}"))?;
    stream.set_read_timeout(Some(Duration::from_secs(2))).ok();
    stream.set_write_timeout(Some(Duration::from_secs(2))).ok();
    stream.write_all(cmd.as_bytes()).map_err(|e| format!("Hyprland socket: {e}"))?;
    let mut out = String::new();
    stream.read_to_string(&mut out).map_err(|e| format!("Hyprland socket: {e}"))?;
    Ok(out.trim().to_owned())
}

/// Hyprland's event socket sends one `event>>data` line per event.
fn watch_events(path: &Path, status: &Mutex<Status>, place: &Sender<()>) {
    let Ok(stream) = UnixStream::connect(path) else { return };
    for line in BufReader::new(stream).lines() {
        let Ok(line) = line else { return };
        let event = event_name(&line);
        if event == "configreloaded" {
            *status.lock().unwrap_or_else(|p| p.into_inner()) = apply();
        }
        if moves_windows(event) && place.send(()).is_err() {
            return;
        }
    }
}

fn event_name(line: &str) -> &str {
    line.split_once(">>").map_or(line, |(event, _)| event)
}

/// Events after which the overlay may no longer be over the game.
fn moves_windows(event: &str) -> bool {
    matches!(
        event,
        "openwindow"
            | "closewindow"
            | "movewindowv2"
            | "fullscreen"
            | "changefloatingmode"
            | "pin"
            | "workspacev2"
            | "moveworkspacev2"
            | "monitoraddedv2"
            | "monitorremovedv2"
            | "configreloaded"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events() {
        assert_eq!(event_name("configreloaded>>"), "configreloaded");
        assert_eq!(event_name("activewindow>>configreloaded,x"), "activewindow");
        assert!(moves_windows(event_name("openwindow>>abc,5,hoodedlay,hoodedlay overlay")));
        assert!(!moves_windows(event_name("activewindowv2>>abc")));
    }

    #[test]
    fn rules_match_the_overlay_title() {
        assert!(LUA_RULE.contains(&format!("^{TITLE}$")));
    }

    fn client(class: &str, title: &str, at: [i32; 2], size: [i32; 2], ws: i64, monitor: i64) -> Client {
        Client {
            address: format!("0x{ws}{}", title.len()),
            class: class.into(),
            title: title.into(),
            at,
            size,
            workspace: Workspace { id: ws, name: ws.to_string() },
            mapped: true,
            hidden: false,
            monitor,
        }
    }

    fn monitors() -> Vec<Monitor> {
        let m = |id, x, w, h, ws| Monitor {
            id,
            x,
            y: 0,
            width: w,
            height: h,
            scale: 1.25,
            transform: 0,
            active_workspace: Workspace { id: ws, name: ws.to_string() },
        };
        vec![m(0, 0, 2560, 1440, 3), m(1, 2048, 1920, 1080, 11)]
    }

    /// What the dev machine showed: Hyprland opened the overlay centred
    /// on the focused monitor, away from the fullscreen game.
    #[test]
    fn moves_the_overlay_onto_the_game() {
        let clients = vec![
            client("steam_app_2694490", "Path of Exile 2", [0, 0], [2048, 1152], 3, 0),
            client("google-chrome", "Path of Exile 2 - poe.ninja", [2065, 38], [1502, 814], 11, 1),
            client("hoodedlay", "hoodedlay", [2823, 38], [729, 814], 11, 1),
            client("hoodedlay", TITLE, [1536, -288], [2836, 1595], 11, 1),
        ];
        assert_eq!(plan(&clients, &monitors()), vec![
            Step::Workspace("3".into()),
            Step::Resize(2048, 1152),
            Step::Move(0, 0),
        ]);
    }

    #[test]
    fn leaves_a_placed_overlay_alone() {
        let clients = vec![
            client("steam_app_2694490", "Path of Exile 2", [0, 0], [2048, 1152], 3, 0),
            client("hoodedlay", TITLE, [0, 0], [2048, 1152], 3, 0),
        ];
        assert!(plan(&clients, &monitors()).is_empty());
    }

    #[test]
    fn without_the_game_covers_the_companion_monitor() {
        let clients = vec![
            client("hoodedlay", "hoodedlay", [2823, 38], [729, 814], 11, 1),
            client("hoodedlay", TITLE, [100, 100], [2048, 1152], 3, 0),
        ];
        assert_eq!(plan(&clients, &monitors()), vec![
            Step::Workspace("11".into()),
            Step::Resize(1536, 864),
            Step::Move(2048, 0),
        ]);
    }

    #[test]
    fn the_steam_class_wins_over_a_window_with_the_same_title() {
        let clients = vec![
            client("google-chrome", "Path of Exile 2", [2065, 38], [1502, 814], 11, 1),
            client("steam_app_2694490", "Path of Exile 2", [0, 0], [2048, 1152], 3, 0),
            client("hoodedlay", TITLE, [0, 0], [2048, 1152], 3, 0),
        ];
        assert!(plan(&clients, &monitors()).is_empty());
    }
}
