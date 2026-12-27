//! Workers publish data independently of either viewport's frame rate.
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

use eframe::egui::{Context, ViewportId};

const ROOT: u8 = 1;
const OVERLAY: u8 = 2;

/// One subscription per shared view. Subscribe before reading the snapshot
/// so a worker completing during the frame cannot leave a stale display.
#[derive(Clone)]
pub struct Repaints {
    ctx: Context,
    targets: Arc<AtomicU8>,
}

impl Repaints {
    pub fn new(ctx: Context) -> Self {
        Self {
            ctx,
            targets: Arc::default(),
        }
    }

    pub fn companion(&self, visible: bool) {
        self.set(ROOT, visible);
    }

    pub fn overlay(&self, visible: bool) {
        self.set(OVERLAY, visible);
    }

    fn set(&self, target: u8, visible: bool) {
        if visible {
            self.targets.fetch_or(target, Ordering::Relaxed);
        } else {
            self.targets.fetch_and(!target, Ordering::Relaxed);
        }
    }

    pub fn notify(&self) {
        self.request(self.targets.load(Ordering::Relaxed));
    }

    /// A clipboard reply can start a search even if both panels were
    /// closed in the meantime. App::logic drains it in that case.
    pub fn completion(&self) {
        let targets = self.targets.load(Ordering::Relaxed);
        self.request(if targets == 0 { ROOT } else { targets });
    }

    fn request(&self, targets: u8) {
        if targets & OVERLAY != 0 {
            self.ctx.request_repaint_of(crate::overlay::viewport_id());
        }
        if targets & ROOT != 0 {
            self.ctx.request_repaint_of(ViewportId::ROOT);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn workers_only_wake_subscribers_and_hidden_jobs_still_finish() {
        let ctx = Context::default();
        let (tx, rx) = mpsc::channel();
        ctx.set_repaint_observer(move |info| tx.send(info.viewport_id).unwrap());
        let panels = Repaints::new(ctx);
        let worker = panels.clone();
        let overlay = crate::overlay::viewport_id();

        worker.notify();
        assert!(rx.try_recv().is_err());
        panels.overlay(true);
        worker.completion();
        assert_eq!(rx.try_iter().collect::<Vec<_>>(), [overlay]);
        panels.companion(true);
        worker.notify();
        assert_eq!(
            rx.try_iter().collect::<Vec<_>>(),
            [overlay, ViewportId::ROOT]
        );
        panels.overlay(false);
        worker.notify();
        assert_eq!(rx.try_iter().collect::<Vec<_>>(), [ViewportId::ROOT]);
        panels.companion(false);
        worker.completion();
        assert_eq!(rx.try_iter().collect::<Vec<_>>(), [ViewportId::ROOT]);
    }
}
