//! Where the game's window is on screen, so the overlay can cover exactly
//! that. It checks the window's identity, focus and position, like a window
//! manager does: nothing is read from or sent to the game itself.

/// `[x, y, w, h]` in physical screen pixels, the window's inside.
pub type Geometry = [i32; 4];

pub const TITLE: &str = "Path of Exile 2";
/// The game under Steam/Proton: `steam_app_<app id>`.
#[cfg(target_os = "linux")]
pub const STEAM_CLASS: &str = "steam_app_2694490";
/// Smaller than this is a launcher or splash, not the game.
const MIN_SIZE: i32 = 400;

fn plausible(g: Geometry) -> bool {
    g[2] >= MIN_SIZE && g[3] >= MIN_SIZE
}

#[cfg(target_os = "linux")]
mod imp {
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::{AtomEnum, ConnectionExt, MapState, Window};
    use x11rb::rust_connection::RustConnection;

    use super::{Geometry, STEAM_CLASS, TITLE, plausible};

    pub struct Finder {
        conn: RustConnection,
        root: Window,
        net_wm_name: u32,
        utf8: u32,
        /// Checked first next time: the window rarely changes.
        last: Option<Window>,
    }

    impl Finder {
        pub fn new() -> Option<Self> {
            let (conn, screen) = x11rb::connect(None).ok()?;
            let root = conn.setup().roots.get(screen)?.root;
            let atom = |name: &[u8]| conn.intern_atom(false, name).ok()?.reply().ok().map(|r| r.atom);
            let net_wm_name = atom(b"_NET_WM_NAME")?;
            let utf8 = atom(b"UTF8_STRING")?;
            Some(Self { conn, root, net_wm_name, utf8, last: None })
        }

        pub fn display(&self) -> (&RustConnection, Window) {
            (&self.conn, self.root)
        }

        /// The tracker may be a second out of date. Check focus on the
        /// copy worker's connection and recheck after the property queries.
        pub fn focused(&self) -> bool {
            focused_game(
                self.root,
                || Some(self.conn.get_input_focus().ok()?.reply().ok()?.focus),
                |w| self.geometry_if_game(w).is_some(),
                |w| Some(self.conn.query_tree(w).ok()?.reply().ok()?.parent),
            )
        }

        pub fn find(&mut self) -> Option<Geometry> {
            if let Some(w) = self.last
                && let Some(g) = self.geometry_if_game(w)
            {
                return Some(g);
            }
            self.last = None;
            let tree = self.conn.query_tree(self.root).ok()?.reply().ok()?;
            for w in tree.children.into_iter().rev() {
                if let Some(g) = self.geometry_if_game(w) {
                    self.last = Some(w);
                    return Some(g);
                }
            }
            None
        }

        fn geometry_if_game(&self, w: Window) -> Option<Geometry> {
            let attrs = self.conn.get_window_attributes(w).ok()?.reply().ok()?;
            if attrs.map_state != MapState::VIEWABLE || attrs.override_redirect {
                return None;
            }
            if !self.is_game(w) {
                return None;
            }
            let geo = self.conn.get_geometry(w).ok()?.reply().ok()?;
            let at = self.conn.translate_coordinates(w, self.root, 0, 0).ok()?.reply().ok()?;
            let g = [
                i32::from(at.dst_x),
                i32::from(at.dst_y),
                i32::from(geo.width),
                i32::from(geo.height),
            ];
            plausible(g).then_some(g)
        }

        fn is_game(&self, w: Window) -> bool {
            let prop = |atom: u32, ty: u32| -> Option<Vec<u8>> {
                Some(self.conn.get_property(false, w, atom, ty, 0, 256).ok()?.reply().ok()?.value)
            };
            if prop(AtomEnum::WM_CLASS.into(), AtomEnum::STRING.into())
                .is_some_and(|c| c.split(|&b| b == 0).any(|part| part == STEAM_CLASS.as_bytes()))
            {
                return true;
            }
            let title = prop(self.net_wm_name, self.utf8)
                .filter(|t| !t.is_empty())
                .or_else(|| prop(AtomEnum::WM_NAME.into(), AtomEnum::STRING.into()));
            title.is_some_and(|t| t == TITLE.as_bytes())
        }
    }

    // Wine can focus a child of the game client. Follow parents only,
    // never siblings or the last window seen by the tracker.
    fn focused_game(
        root: Window,
        mut focus: impl FnMut() -> Option<Window>,
        is_game: impl Fn(Window) -> bool,
        parent: impl Fn(Window) -> Option<Window>,
    ) -> bool {
        let Some(initial) = focus() else { return false };
        let mut w = initial;
        for _ in 0..32 {
            if w <= 1 || w == root {
                return false; // None, PointerRoot, or the desktop
            }
            if is_game(w) {
                return focus() == Some(initial);
            }
            let Some(next) = parent(w) else { return false };
            w = next;
        }
        false
    }

    #[test]
    fn focus_must_stay_on_a_game_window_or_its_child() {
        let check = |before, after| {
            let mut replies = [before, after].into_iter();
            focused_game(9, || replies.next().flatten(), |w| w == 10, |w| match w {
                11 => Some(10),
                12 => Some(9),
                _ => None,
            })
        };
        assert!(check(Some(10), Some(10)));
        assert!(check(Some(11), Some(11)));
        assert!(!check(Some(11), Some(12)));
        assert!(!check(Some(10), None));
        for w in [None, Some(0), Some(1), Some(9), Some(12), Some(13)] {
            assert!(!check(w, w));
        }
    }
}

#[cfg(windows)]
mod imp {
    use windows_sys::Win32::Foundation::{HWND, POINT, RECT};
    use windows_sys::Win32::Graphics::Gdi::ClientToScreen;
    use windows_sys::Win32::UI::WindowsAndMessaging::{FindWindowW, GetClientRect, GetForegroundWindow, IsIconic, IsWindowVisible};

    use super::{Geometry, TITLE, plausible};

    pub struct Finder {
        title: Vec<u16>,
    }

    impl Finder {
        pub fn new() -> Option<Self> {
            Some(Self { title: TITLE.encode_utf16().chain(Some(0)).collect() })
        }

        /// The window's client area, in physical pixels (winit makes the
        /// process per-monitor DPI aware).
        pub fn find(&mut self) -> Option<Geometry> {
            self.window().map(|(_, geometry)| geometry)
        }

        pub fn focused(&self) -> bool {
            let Some((game, _)) = self.window() else { return false };
            // SAFETY: returns the foreground top-level window or null.
            unsafe { GetForegroundWindow() == game }
        }

        fn window(&self) -> Option<(HWND, Geometry)> {
            // SAFETY: `title` is NUL-terminated UTF-16 that outlives the call;
            // the other calls get a window handle Windows just gave us and
            // valid, writable out-parameters.
            unsafe {
                let hwnd = FindWindowW(std::ptr::null(), self.title.as_ptr());
                if hwnd.is_null() || IsWindowVisible(hwnd) == 0 || IsIconic(hwnd) != 0 {
                    return None;
                }
                let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
                if GetClientRect(hwnd, &mut r) == 0 {
                    return None;
                }
                let mut p = POINT { x: 0, y: 0 };
                if ClientToScreen(hwnd, &mut p) == 0 {
                    return None;
                }
                let g = [p.x, p.y, r.right - r.left, r.bottom - r.top];
                plausible(g).then_some((hwnd, g))
            }
        }
    }
}

#[cfg(not(any(target_os = "linux", windows)))]
mod imp {
    use super::Geometry;

    pub struct Finder;

    impl Finder {
        pub fn new() -> Option<Self> {
            None
        }

        pub fn find(&mut self) -> Option<Geometry> {
            None
        }
    }
}

pub use imp::Finder;

/// Gives the game keyboard focus again after focus mode. Windows only: on
/// Hyprland the overlay hands focus back itself, and elsewhere on X11 the
/// player clicks the game.
#[cfg(windows)]
pub fn focus_game() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{FindWindowW, SetForegroundWindow};
    let title: Vec<u16> = TITLE.encode_utf16().chain(Some(0)).collect();
    // SAFETY: `title` is NUL-terminated UTF-16 that outlives both calls.
    unsafe {
        let hwnd = FindWindowW(std::ptr::null(), title.as_ptr());
        if !hwnd.is_null() {
            SetForegroundWindow(hwnd);
        }
    }
}

#[cfg(not(windows))]
pub fn focus_game() {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plausible_sizes() {
        assert!(plausible([0, 0, 1920, 1080]));
        assert!(!plausible([0, 0, 300, 200]));
    }

    /// Finds the running game on this machine and prints where it is.
    /// `cargo test real_game_window -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn real_game_window() {
        let found = Finder::new().expect("no display").find();
        println!("game window: {found:?}");
        assert!(found.is_some(), "is the game running?");
    }
}
