// Release builds on Windows shouldn't open a console window.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod api;
mod auth;
mod client_log;
mod config;
mod item;
mod overlay;
mod price_check;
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
    if let Ok(icon) = eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon/hoodedlay.png")) {
        viewport = viewport.with_icon(icon);
    }
    let settings = SettingsView::new();
    if settings.overlay_enabled() {
        // glow picks one GL config for every window from the main one's
        // flags, so the overlay can only be see-through if this is too. The
        // main window paints an opaque backdrop, so it looks the same.
        viewport = viewport.with_transparent(true);
    }
    #[cfg_attr(not(target_os = "linux"), allow(unused_mut))]
    let mut options = eframe::NativeOptions {
        viewport,
        // OpenGL: transparent windows work with it on Windows and X11,
        // which the overlay needs.
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };
    // Wayland won't let a window place itself, stay on top or let clicks
    // through, and global hotkeys need X11 too. The game runs on XWayland
    // (Proton), so the overlay does as well.
    #[cfg(target_os = "linux")]
    if settings.overlay_enabled() {
        options.event_loop_builder = Some(Box::new(|builder| {
            use winit::platform::x11::EventLoopBuilderExtX11;
            builder.with_x11();
        }));
    }
    eframe::run_native(
        "hoodedlay",
        options,
        Box::new(|cc| Ok(Box::new(App::new(cc.egui_ctx.clone(), settings)))),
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

struct App {
    account: Account,
    view: View,
    runs: RunsView,
    settings: SettingsView,
    overlay: Overlay,
    show_account: bool,
    /// `Err` if the trade client couldn't start.
    price_check: Result<PriceCheck, String>,
    profile: Shared<Result<api::Profile, String>>,
    ctx: egui::Context,
}

impl App {
    fn new(ctx: egui::Context, settings: SettingsView) -> Self {
        let repaint_ctx = ctx.clone();
        let account = match OAuthConfig::from_env()
            .and_then(|cfg| Auth::new(cfg, move || repaint_ctx.request_repaint()))
        {
            Ok(auth) => Account::Enabled(auth),
            Err(e) => Account::Disabled(e.to_string()),
        };
        let contact = std::env::var("HOODEDLAY_CONTACT").ok().filter(|c| !c.trim().is_empty());
        Self {
            account,
            view: View::PriceCheck,
            runs: RunsView::new(ctx.clone()),
            overlay: Overlay::new(&ctx, settings.overlay_enabled()),
            settings,
            show_account: false,
            price_check: PriceCheck::new(ctx.clone(), contact.as_deref()),
            profile: Arc::new(Mutex::new(None)),
            ctx,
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
            ctx.request_repaint();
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
        self.settings.save_now();
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.settings.sync(&self.ctx);
        let palette = self.settings.palette();
        theme::backdrop::paint(
            &self.ctx.layer_painter(egui::LayerId::background()),
            self.ctx.content_rect(),
            &palette,
        );
        egui::Panel::top("top_bar").frame(palette.bar_frame(ui.style())).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.heading("hoodedlay");
                ui.separator();
                ui.selectable_value(&mut self.view, View::PriceCheck, "Price check");
                ui.selectable_value(&mut self.view, View::Runs, "Runs");
                ui.selectable_value(&mut self.view, View::Settings, "Settings");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button(self.account_label()).clicked() {
                        self.show_account = !self.show_account;
                    }
                });
            });
        });
        egui::Panel::bottom("notice").frame(palette.bar_frame(ui.style())).show(ui, |ui| {
            ui.small(GGG_NOTICE);
        });
        egui::CentralPanel::default().show(ui, |ui| match self.view {
            View::PriceCheck => match &mut self.price_check {
                Ok(pc) => pc.ui(ui),
                Err(e) => {
                    ui.colored_label(ui.visuals().error_fg_color, format!("Price check unavailable: {e}"));
                }
            },
            View::Runs => self.runs.ui(ui),
            View::Settings => self.settings.ui(ui, Some(&self.overlay)),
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

        self.overlay.ui(
            &self.ctx.clone(),
            self.settings.overlay_mut(),
            self.price_check.as_mut().ok(),
            &mut self.runs,
        );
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
