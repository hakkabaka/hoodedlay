//! The one keystroke hoodedlay sends: Ctrl+C to the focused game window, so
//! the price check hotkey copies the hovered item itself. Sent once per
//! hotkey press, never otherwise. It's the same key the player would press,
//! and it doesn't reach GGG's servers.
//!
//! X11 XTEST on Linux (the game runs on XWayland, so it receives it),
//! `SendInput` on Windows.

#[cfg(any(target_os = "linux", windows))]
const FOCUS_ERROR: &str = "Focus Path of Exile 2 and try again.";

#[cfg(target_os = "linux")]
mod imp {
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::{ConnectionExt, KEY_PRESS_EVENT, KEY_RELEASE_EVENT, Keycode};
    use x11rb::protocol::xtest::ConnectionExt as _;

    const XK_C: u32 = 0x0063;
    const XK_CONTROL_L: u32 = 0xffe3;
    const XK_CONTROL_R: u32 = 0xffe4;

    pub fn send_copy() -> Result<(), String> {
        let finder = crate::overlay::game_window::Finder::new().ok_or(super::FOCUS_ERROR)?;
        let (conn, root) = finder.display();
        let err = |e: &dyn std::fmt::Display| e.to_string();
        conn.xtest_get_version(2, 2)
            .map_err(|e| err(&e))?
            .reply()
            .map_err(|_| "the X server has no XTEST extension".to_owned())?;

        let (min, max) = (conn.setup().min_keycode, conn.setup().max_keycode);
        let map = conn
            .get_keyboard_mapping(min, max - min + 1)
            .map_err(|e| err(&e))?
            .reply()
            .map_err(|e| err(&e))?;
        let per = usize::from(map.keysyms_per_keycode).max(1);
        let code_of = |sym: u32| -> Option<Keycode> {
            map.keysyms.chunks(per).position(|syms| syms.contains(&sym)).map(|i| min + i as u8)
        };
        let c = code_of(XK_C).ok_or("no key for C on this keyboard layout")?;
        let ctrl = code_of(XK_CONTROL_L).ok_or("no Ctrl key on this keyboard layout")?;

        // The player may still be holding Ctrl from the hotkey: then leave
        // it alone, so the game doesn't see it released under their finger.
        let keys = conn.query_keymap().map_err(|e| err(&e))?.reply().map_err(|e| err(&e))?.keys;
        let down = |code: Keycode| keys[usize::from(code / 8)] & (1 << (code % 8)) != 0;
        let ctrl_held = down(ctrl) || code_of(XK_CONTROL_R).is_some_and(down);

        let send = |kind: u8, code: Keycode| {
            conn.xtest_fake_input(kind, code, x11rb::CURRENT_TIME, root, 0, 0, 0).map(|_| ())
        };
        let mut events = Vec::new();
        if !ctrl_held {
            events.push((KEY_PRESS_EVENT, ctrl));
        }
        events.extend([(KEY_PRESS_EVENT, c), (KEY_RELEASE_EVENT, c)]);
        if !ctrl_held {
            events.push((KEY_RELEASE_EVENT, ctrl));
        }
        if !finder.focused() {
            return Err(super::FOCUS_ERROR.into());
        }
        for (kind, code) in events {
            send(kind, code).map_err(|e| err(&e))?;
        }
        conn.flush().map_err(|e| err(&e))?;
        // Wait for the server to process the events before the connection closes.
        conn.get_input_focus().map_err(|e| err(&e))?.reply().map_err(|e| err(&e))?;
        Ok(())
    }
}

#[cfg(windows)]
mod imp {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput, VK_CONTROL,
    };

    const VK_C: u16 = 0x43;

    fn key(vk: u16, up: bool) -> INPUT {
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT { wVk: vk, wScan: 0, dwFlags: if up { KEYEVENTF_KEYUP } else { 0 }, time: 0, dwExtraInfo: 0 },
            },
        }
    }

    pub fn send_copy() -> Result<(), String> {
        // SAFETY: plain Win32 calls; `inputs` is a valid array for the
        // length passed, and `cbsize` is the size of one element.
        unsafe {
            let ctrl_held = GetAsyncKeyState(i32::from(VK_CONTROL)) as u16 & 0x8000 != 0;
            let mut inputs = Vec::new();
            if !ctrl_held {
                inputs.push(key(VK_CONTROL, false));
            }
            inputs.extend([key(VK_C, false), key(VK_C, true)]);
            if !ctrl_held {
                inputs.push(key(VK_CONTROL, true));
            }
            let finder = crate::overlay::game_window::Finder::new().ok_or(super::FOCUS_ERROR)?;
            if !finder.focused() {
                return Err(super::FOCUS_ERROR.into());
            }
            let sent = SendInput(inputs.len() as u32, inputs.as_ptr(), std::mem::size_of::<INPUT>() as i32);
            if sent as usize == inputs.len() {
                Ok(())
            } else {
                Err("Windows blocked the copy keystroke (is the game running as administrator?)".into())
            }
        }
    }
}

#[cfg(not(any(target_os = "linux", windows)))]
mod imp {
    pub fn send_copy() -> Result<(), String> {
        Err("copying from the game isn't supported on this system".into())
    }
}

pub use imp::send_copy;
