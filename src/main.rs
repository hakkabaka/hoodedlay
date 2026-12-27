// Linux on Wayland only (the overlay runs on XWayland, like the game).
#[cfg(not(target_os = "linux"))]
compile_error!("hoodedlay supports Linux only");

mod api;
mod auth;
mod client_log;
mod config;
mod item;
mod overlay;
mod pacing;
mod price_check;
mod repaint;
mod runs;
mod runs_view;
mod settings;
mod settings_view;
mod theme;
mod trade;

use std::sync::{Arc, Mutex};

use eframe::egui;

use auth::{Auth, AuthStatus};
use config::OAuthConfig;
use overlay::Overlay;
use price_check::PriceCheck;
use runs_view::RunsView;
use settings_view::SettingsView;

const GGG_NOTICE: &str = "This product isn't affiliated with or endorsed by Grinding Gear Games in any way.";

fn main() -> eframe::Result {
    let mut viewport = egui::ViewportBuilder::default().with_inner_size([760.0, 620.0]);
    // Title bar and taskbar icon. Bundled, so it can't fail at runtime
    // unless the file is corrupt; then the OS default is fine.
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon/hoodedlay.png")).ok().map(Arc::new);
    if let Some(icon) = &icon {
        viewport = viewport.with_icon(icon.clone());
    }
    let settings = SettingsView::new();
    if settings.overlay_enabled() {
        // glow picks one GL config for every window from the main one's
        // flags, so the overlay can only be see-through if this is too. The
        // main window paints an opaque backdrop, so it looks the same.
        viewport = viewport.with_transparent(true);
    }
    let mut options = eframe::NativeOptions {
        viewport,
        // OpenGL: transparent windows work with it on X11, which the
        // overlay needs.
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };
    // A vsync'd swap blocks the one render thread for about a second when
    // the companion is on a hidden workspace, freezing the overlay too.
    // Each window paces itself instead (see `pacing`).
    options.glow_options.vsync = false;
    // Wayland won't let a window place itself, stay on top or let clicks
    // through, and global hotkeys need X11 too. The game runs on XWayland
    // (Proton), so the overlay does as well.
    if settings.overlay_enabled() {
        options.event_loop_builder = Some(Box::new(|builder| {
            use winit::platform::x11::EventLoopBuilderExtX11;
            builder.with_x11();
        }));
    }
    eframe::run_native(
        "hoodedlay",
        options,
        Box::new(|cc| Ok(Box::new(App::new(cc.egui_ctx.clone(), settings, icon)))),
    )
}

type Shared<T> = Arc<Mutex<Option<T>>>;

/// Logging in is optional: features that don't need the PoE account API
/// (price check, overlay) must work without it.
enum Account {
    /// No client ID configured; the reason is shown in the Account window.
    Disabled(String),
    Enabled(Auth),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum View {
    PriceCheck,
    Runs,
    Settings,
}

// Both viewport callbacks run on the event loop. Workers only send results,
// and never acquire this lock.
struct Views {
    runs: RunsView,
    settings: SettingsView,
    price_check: Result<PriceCheck, String>,
    panels: overlay::Panels,
}

impl Views {
    // Whichever viewport runs first consumes the reply exactly once.
    fn update_price(&mut self) {
        if let Ok(price) = &mut self.price_check {
            price.update();
            if price.take_close() {
                self.panels.close_price();
            }
        }
    }
}

struct App {
    backdrop: theme::backdrop::Cache,
    icon: Option<egui::TextureHandle>,
    account: Account,
    view: View,
    views: Arc<Mutex<Views>>,
    overlay: Overlay,
    show_account: bool,
    profile: Shared<Result<api::Profile, String>>,
    ctx: egui::Context,
    pacer: pacing::Pacer,
}

impl App {
    fn new(ctx: egui::Context, settings: SettingsView, icon: Option<Arc<egui::IconData>>) -> Self {
        let repaint_ctx = ctx.clone();
        let account = match OAuthConfig::from_env()
            .and_then(|cfg| Auth::new(cfg, move || repaint_ctx.request_repaint_of(egui::ViewportId::ROOT)))
        {
            Ok(auth) => Account::Enabled(auth),
            Err(e) => Account::Disabled(e.to_string()),
        };
        let contact = std::env::var("HOODEDLAY_CONTACT").ok().filter(|c| !c.trim().is_empty());
        let icon = icon.map(|icon| {
            let size = [icon.width as usize, icon.height as usize];
            let image = egui::ColorImage::from_rgba_unmultiplied(size, &icon.rgba);
            ctx.load_texture("hoodedlay", image, egui::TextureOptions::LINEAR)
        });
        let overlay = Overlay::new(&ctx, settings.overlay_enabled());
        let views = Views {
            panels: overlay::Panels::new(&overlay),
            runs: RunsView::new(ctx.clone()),
            settings,
            price_check: PriceCheck::new(ctx.clone(), contact.as_deref()),
        };
        Self {
            backdrop: Default::default(),
            icon,
            account,
            view: View::PriceCheck,
            views: Arc::new(Mutex::new(views)),
            overlay,
            show_account: false,
            profile: Arc::new(Mutex::new(None)),
            ctx,
            pacer: Default::default(),
        }
    }

    fn account_label(&self) -> String {
        match &self.account {
            Account::Disabled(_) => "Account: off".into(),
            Account::Enabled(auth) => match auth.status() {
                AuthStatus::LoggedIn { username, .. } => format!("Account: {username}"),
                AuthStatus::LoggedOut => "Account: logged out".into(),
                _ => "Account: …".into(),
            },
        }
    }

    fn fetch_profile(&self, auth: &Auth) {
        let auth = auth.clone();
        let slot = self.profile.clone();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let result = api::profile(&auth).map_err(|e| e.to_string());
            *slot.lock().unwrap() = Some(result);
            ctx.request_repaint_of(egui::ViewportId::ROOT);
        });
    }

    fn auth_panel(&self, ui: &mut egui::Ui, auth: &Auth) {
        match auth.status() {
            AuthStatus::Restoring => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Restoring session…");
                });
            }
            AuthStatus::LoggedOut => {
                ui.label("Not logged in.");
                if ui.button("Log in with Path of Exile").clicked() {
                    *self.profile.lock().unwrap() = None;
                    auth.login();
                }
            }
            AuthStatus::WaitingForBrowser { url } => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Finish logging in in your browser…");
                });
                ui.horizontal(|ui| {
                    if ui.button("Copy login link").clicked() {
                        ui.ctx().copy_text(url);
                    }
                    if ui.button("Cancel").clicked() {
                        auth.cancel_login();
                    }
                });
            }
            AuthStatus::Working => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Talking to pathofexile.com…");
                });
            }
            AuthStatus::LoggedIn { username, .. } => {
                ui.label(format!("Logged in as {username}"));
                ui.horizontal(|ui| {
                    if ui.button("Fetch profile").clicked() {
                        self.fetch_profile(auth);
                    }
                    if ui.button("Log out").clicked() {
                        *self.profile.lock().unwrap() = None;
                        auth.logout();
                    }
                });
                match &*self.profile.lock().unwrap() {
                    Some(Ok(p)) => {
                        ui.label(format!("Profile: {} ({})", p.name, p.uuid));
                    }
                    Some(Err(e)) => {
                        ui.colored_label(ui.visuals().error_fg_color, e);
                    }
                    None => {}
                }
            }
        }
        if let Some(err) = auth.error() {
            ui.colored_label(ui.visuals().error_fg_color, err);
        }
        if let Some(warn) = auth.warning() {
            ui.colored_label(ui.visuals().warn_fg_color, warn);
        }
    }
}

impl eframe::App for App {
    /// Transparent, so the overlay viewport shows the game through it. The
    /// main window paints its backdrop over the whole of itself.
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0; 4]
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        // The background saver may still hold the last change.
        self.views.lock().unwrap().settings.save_now();
    }

    fn logic(&mut self, _ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.views.lock().unwrap().update_price();
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.pacer.wait();
        let shared = self.views.clone();
        let mut views = shared.lock().unwrap();
        let restyled = views.settings.sync(&self.ctx);
        // eframe can run a hidden parent just to keep its child alive.
        // Keep registering the overlay, but skip companion layout and timers.
        if ui.input(|i| i.viewport().visible() == Some(false)) {
            views.runs.repaint.companion(false);
            if let Ok(price) = &views.price_check {
                price.repaint.companion(false);
            }
            drop(views);
            self.overlay.ui(&self.ctx, &self.views, restyled);
            return;
        }
        let palette = views.settings.palette();
        self.backdrop.paint(
            &self.ctx.layer_painter(egui::LayerId::background()),
            self.ctx.content_rect(),
            &palette,
        );
        let bar = palette.bar_frame(ui.style());
        egui::Panel::top("top_bar").frame(bar).show(ui, |ui| {
            let compact = ui.available_width() < palette.font_size * 40.0;
            ui.horizontal_wrapped(|ui| {
                if !compact {
                    if let Some(icon) = &self.icon {
                        ui.image((icon.id(), egui::Vec2::splat(28.0)));
                    }
                    ui.heading("hoodedlay");
                    ui.separator();
                }
                for (view, title) in [
                    (View::PriceCheck, "Price check"),
                    (View::Runs, "Runs"),
                    (View::Settings, "Settings"),
                ] {
                    let tab = ui.selectable_value(&mut self.view, view, title);
                    if self.view == view {
                        let stroke = egui::Stroke::new(2.0, ui.visuals().hyperlink_color);
                        ui.painter().hline(tab.rect.x_range(), tab.rect.bottom() + 2.0, stroke);
                    }
                }
                let label = self.account_label();
                let button = egui::Button::new(if compact { "Account" } else { &label })
                    .selected(self.show_account)
                    .truncate();
                if compact {
                    if ui.add(button).on_hover_text(&label).clicked() {
                        self.show_account = !self.show_account;
                    }
                } else {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.add(button).on_hover_text(&label).clicked() {
                            self.show_account = !self.show_account;
                        }
                    });
                }
            });
        });
        egui::Panel::bottom("notice").frame(bar).show(ui, |ui| {
            ui.small(GGG_NOTICE);
        });
        views.runs.repaint.companion(self.view == View::Runs);
        if let Ok(price) = &views.price_check {
            price.repaint.companion(self.view == View::PriceCheck);
        }
        egui::CentralPanel::default().frame(palette.content_frame(ui.style())).show(ui, |ui| match self.view {
            View::PriceCheck => match &mut views.price_check {
                Ok(pc) => pc.ui(ui),
                Err(e) => {
                    ui.colored_label(ui.visuals().error_fg_color, format!("Price check unavailable: {e}"));
                }
            },
            View::Runs => views.runs.ui(ui),
            View::Settings => views.settings.ui(ui, Some(&self.overlay)),
        });

        let mut open = self.show_account;
        egui::Window::new("Account")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .show(&self.ctx.clone(), |ui| match &self.account {
                Account::Enabled(auth) => self.auth_panel(ui, &auth.clone()),
                Account::Disabled(reason) => {
                    ui.label("Logging in is optional; it's only needed for account data (characters, stashes).");
                    ui.label(format!("Login is off: {reason}."));
                    ui.label("To enable it, set HOODEDLAY_CLIENT_ID and HOODEDLAY_CONTACT, then restart.");
                }
            });
        self.show_account = open;

        drop(views);
        self.overlay.ui(&self.ctx, &self.views, restyled);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn bundled_window_icon_decodes() {
        let icon = eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon/hoodedlay.png")).unwrap();
        assert_eq!((icon.width, icon.height), (256, 256));
    }
}
