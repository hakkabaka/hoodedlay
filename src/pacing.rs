//! Frame pacing without vsync.
//!
//! With vsync, every buffer swap waits for the window's next vblank. Under
//! XWayland a window Hyprland isn't showing (the companion on another
//! workspace, or behind the fullscreen game) gets a fake vblank once a
//! second, so its swap blocks for about a second. eframe draws every
//! viewport on one thread, so one companion repaint froze the overlay.
//! The app swaps without waiting instead (the compositor still shows only
//! whole frames, so nothing tears) and caps each window's frame rate here,
//! so continuous animations such as a spinner don't spin a CPU core.

use std::time::{Duration, Instant};

/// About 144 fps, the game monitor's rate on the dev machine.
const MIN_FRAME: Duration = Duration::from_micros(6_900);

/// One per viewport.
#[derive(Default)]
pub struct Pacer {
    last: Option<Instant>,
}

impl Pacer {
    /// Call at the start of a frame. Sleeps only when frames come back to
    /// back faster than the cap; a frame after a pause starts at once.
    pub fn wait(&mut self) {
        if let Some(last) = self.last {
            let next = last + MIN_FRAME;
            let now = Instant::now();
            if next > now {
                std::thread::sleep(next - now);
            }
        }
        self.last = Some(Instant::now());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caps_back_to_back_frames_but_not_the_first() {
        let mut p = Pacer::default();
        let t = Instant::now();
        p.wait();
        assert!(t.elapsed() < MIN_FRAME);
        for _ in 0..5 {
            p.wait();
        }
        assert!(t.elapsed() >= MIN_FRAME * 5);
    }
}
