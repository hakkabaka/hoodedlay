//! Where the game window is. A worker follows it and
//! wakes the UI only when it appears, moves, resizes or goes away, so the
//! overlay can sit exactly over it.

use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use super::game_window::{Finder, Geometry};

// Full desktop scans are relatively expensive. Once found, both platforms
// can check a single window cheaply, including while it is being dragged.
const DISCOVER: Duration = Duration::from_secs(1);
const TRACK: Duration = Duration::from_millis(150);

pub struct GameTracker {
    game: Arc<Mutex<Option<Geometry>>>,
}

impl GameTracker {
    /// `wake` asks the overlay to repaint. The thread ends when this is dropped.
    pub fn spawn(wake: impl Fn() + Send + 'static) -> Self {
        let game = Arc::new(Mutex::new(None));
        let weak = Arc::downgrade(&game);
        std::thread::Builder::new()
            .name("overlay-game-window".into())
            .spawn(move || poll(&weak, &wake))
            .expect("spawn game window thread");
        Self { game }
    }

    /// The game window's inside, in physical pixels, if it's open.
    pub fn game(&self) -> Option<Geometry> {
        *self.game.lock().unwrap_or_else(|p| p.into_inner())
    }
}

fn poll(weak: &Weak<Mutex<Option<Geometry>>>, wake: &dyn Fn()) {
    let Some(mut finder) = Finder::new() else {
        return;
    };
    loop {
        let Some(game) = weak.upgrade() else { return };
        let found = finder.find();
        let changed = {
            let mut g = game.lock().unwrap_or_else(|p| p.into_inner());
            std::mem::replace(&mut *g, found) != found
        };
        drop(game);
        if changed {
            wake();
        }
        std::thread::sleep(if found.is_some() { TRACK } else { DISCOVER });
    }
}
