# hoodedlay

A companion app and in-game overlay for Path of Exile 2, written in Rust with egui.

## Supported systems

- **Linux on Wayland only**, Hyprland first (the dev machine runs it). Windows support was dropped (2026-12-27) and its code removed; `main.rs` refuses to compile for any other OS. Don't add `#[cfg]` platform branches.
- The game runs through Proton on XWayland, so the overlay runs on XWayland too (winit's X11 backend). Other Wayland compositors should work where XWayland does, but only Hyprland gets automatic setup (`hyprland.rs`).
- Keep compositor-specific code in small, isolated modules.
- Platform services in use: Secret Service keyring for secrets, system browser for OAuth, loopback HTTP for the OAuth redirect.
- Never hardcode a path layout. Get config and data directories from the OS (XDG), not hardcoded paths.

## Architecture

- **Companion app**: a normal window built with `eframe`. It holds the full UI: settings, OAuth login, character and stash views, and history.
- **Overlay**: our own implementation on top of egui/eframe (no third-party overlay crate). It's a transparent, undecorated, always-on-top viewport over the game window. Normally it's display-only and every click passes through to the game; in focus mode (a hotkey) it takes mouse and keyboard so panels can be clicked, moved and resized. It shows only small panels, toggled by hotkeys.
- **Core**: shared logic with no UI code. It covers the PoE API client, game state, log parsing, and config. Both front ends use it.
- Keep the UI thin. Network and file I/O run off the UI thread, and results come back through channels. Never block inside `ui()` or `gui_run()`.

## Data sources

- **Official PoE API** (https://www.pathofexile.com/developer/docs):
  - Uses OAuth 2.1. This is a public desktop client, so it uses PKCE with a localhost redirect. The client ID comes from registering the app with GGG.
  - Every request needs the User-Agent `OAuth {clientId}/{version} (contact: {contact})`.
  - Respect the `X-Rate-Limit-*` headers and the `Retry-After` header on a 429. Throttle up front; don't wait to hit the limit.
  - PoE 2 data lives under the `poe2` realm.
- **Client.txt log**: tail the game log to pick up zone changes, whispers, and similar events. Read it only; never write to it.
- **Clipboard**: when Ctrl+C is pressed on an item, the game puts the item text on the clipboard. Parse that for item lookups. The price check hotkey sends that Ctrl+C itself (see the GGG rules below).

## Auth (`src/auth/`)

- Optional. With no client ID configured, login is switched off and the app runs normally. Only account-data features (characters, stashes) may require it. Price check, the overlay and similar features must work logged out.
- Public client: Authorization Code + PKCE (S256), no client secret. Redirect to a loopback listener on `127.0.0.1:<port>`, which must match the URI registered with GGG.
- Config from env: `HOODEDLAY_CLIENT_ID`, `HOODEDLAY_CONTACT` (both required), `HOODEDLAY_REDIRECT_URI` (default `http://127.0.0.1:8080/callback`), `HOODEDLAY_SCOPES`.
- Public-client tokens: access lasts 10 h, refresh 7 days. Refresh tokens rotate (the old one dies at once), and a new one inherits the old expiry. Save rotated tokens straight away, and never refresh in parallel (`Auth` holds the token lock across a refresh).
- Tokens live only in the OS keyring (`store.rs`), never on disk in plaintext. `TokenSet`'s `Debug` output redacts the tokens.
- Get API tokens through `Auth::access_token()` (blocking; it refreshes when needed). On a 401, call `invalidate_access_token()` and retry once.

## Price check (`src/item.rs`, `src/trade/`, `src/price_check.rs`)

- Pipeline: item text (clipboard via `arboard`, or pasted) → `item::parse` → `trade::query::Search` (editable filters) → trade search → fetch the first 10 listings.
- Market search for rares and magic items: an exact copy is rarely listed, so the default search is the base type, plus pseudo totals (`trade::pseudo`: elemental and chaos resistance, life, non-local ES and movement speed, summed over every mod) as required filters. The other explicit mods go into a `count` group (`Mode::Similar`), and a listing needs half of them (`similar_min`). Mods a searched total covers are unticked. Fractured mods stay required. Uniques keep the exact search by name. It's still one search per action: never retry with looser filters automatically.
- Uses the PoE 2 trade site backend `https://www.pathofexile.com/api/trade2/...` (realm `poe2`). It needs no login, but it isn't GGG's documented API.
- **Rate limits are strict**: search allows 5 per 10 s, 15 per 60 s and 30 per 5 min; going over locks the IP out for up to 30 min. Every request goes through `trade::limiter`, which learns the rules from the `X-Rate-Limit-Ip` and `-State` headers. Never add automatic or background searches: one user action means at most one search plus one fetch.
- Trade data (`/data/leagues|stats|items|static`) is cached for 24 h in the OS cache dir (`<cache>/hoodedlay/trade/`).
- Stat matching quirks of the trade data:
  - Templates drop the leading `+` (`# to Strength`).
  - "reduced" and "less" mods are the "increased" and "more" stats with negative values.
  - Armour and weapons use `… (Local)` variants.
  - Some stats span two lines.
  - Rune mods are in the `rune` group (labelled "Augment").
- The parser handles both the plain Ctrl+C format and the advanced Ctrl+Alt+C format (`{ Prefix Modifier … }` headers, `103(101-110)%` roll ranges).
- Live check, which makes real requests: `cargo test live -- --ignored --nocapture`.

## Runs (`src/client_log.rs`, `src/runs/`, `src/runs_view.rs`)

- `client_log` parses Client.txt lines. Match messages only from the start of the text after the `[… Client N]` tag, so chat can't fake events.
- Session: from the first area after a login (`Async connecting to *.login.*`) until the next login, `Closing game gracefully`, or `LOG FILE OPENING`. Run: one area instance (area id + seed), with repeat visits merged. Hideouts, towns and AFK (`AFK mode is now ON/OFF`) pause the timer.
- History lives in SQLite (`<data>/hoodedlay/runs.sqlite`, `rusqlite` with `bundled`). Client.txt is re-read on start and upserted by stable keys. Deletes are tombstones (`deleted = 1`), so a re-import can't resurrect them and they can be undone.
- Only the worker thread (`runs::watch`) touches the log and the DB. The UI sends `Command`s and reads `Snapshot`s.
- Loot values are typed by hand: Client.txt has no item pickups, and reading game memory is off-limits.
- Check against the real log on this machine: `cargo test real_log -- --ignored --nocapture`.

## Appearance (`src/theme/`, `src/settings.rs`, `src/settings_view.rs`)

- A theme is a `Palette`: 10 colours, dark/light, corner radius, border width, text size, spacing, body/heading/mono fonts, heading scale, backdrop and its strength, and window glow. It maps to a full egui `Style`, and hover, pressed and selection shades are derived. There are five base presets (Iron, Grimoire, Sakura, Ember, Parchment). `ThemeSettings` stores the base plus the user's edited palette. `#[serde(default)]` on `Palette` keeps older settings files loading.
- Fonts (`theme/fonts.rs`): bundled OFL Latin subsets in `assets/fonts/`, compiled in with `include_bytes!`, with their licences (`include_str!`, shown under Settings → Font licences). egui's defaults stay as fallbacks for other scripts. Every font also gets its own family (`FontChoice::family`), so pickers and theme cards can draw in it. Fonts are only rebuilt when they change.
- Backdrops (`theme/backdrop.rs`): vector shapes only (gradients, vignettes, seeded detail), with no image assets. Positions are relative to the rect, so they're stable across frames. The app paints the backdrop on the background layer each frame. `panel_fill` is transparent so it shows through, and the top and bottom bars use `Palette::bar_frame`.
- Our own designs only: no game art, fonts or assets.
- Settings are JSON at `<config>/hoodedlay/settings.json`, saved on a background thread and again in `on_exit`. `SettingsView::sync` runs every frame and restyles only on change.
- Don't hard-code colours in views. Use `ui.visuals()` (warn/error/selection) or `theme::success`.
- egui's default fonts lack many symbols (`●`, `✔`, `✕`). They panic in tests and show as boxes in the app. Draw them (`theme::dot`) or use words.
- `presets_are_readable` checks WCAG contrast for every preset. Render the Settings tab in each theme to PNGs: `HOODEDLAY_SHOTS=<dir> cargo test render_themes -- --ignored`.

## Overlay (`src/overlay/`)

- The overlay uses a deferred egui viewport in the same process. Its input and repaints run independently of the companion window. Both callbacks share `Views` on the event loop. Keep native hotkey registration on the main thread and route hotkey events to the overlay viewport.
- glow renderer. glow picks one GL config for every window from the main window's flags, so the main window is created transparent too (it paints an opaque backdrop), or the overlay renders black.
- No vsync (`pacing.rs`). eframe draws every viewport on one thread, and under XWayland a vsync'd swap of a window Hyprland isn't showing blocks for about 1 s. The companion is usually on another workspace, so each companion repaint froze the overlay. Each viewport calls `Pacer::wait` at the start of its frame instead (capped at about 144 fps).
- Covers the game window, found by title `Path of Exile 2` or Steam class `steam_app_2694490` (`game_window.rs`, polled by `tracker.rs`). The copy shortcut also verifies foreground focus before sending Ctrl+C.
- Hotkeys via `global-hotkey` (X11 grabs). Price check fires on key release: while a grabbed key is held, X11 sends the keyboard to us, so the Ctrl+C wouldn't reach the game.
- Hyprland, with no user setup (`hyprland.rs`): registers a runtime window rule through an `eval` request on the IPC socket (Lua, 0.53+; `keyword windowrule` before that): float, pin, no focus, no blur/shadow/border. It's re-registered on `configreloaded`. Focus mode lifts `no_focus` with `set_prop`, then gives focus back to the window that had it. Never edit the user's Hyprland config.
- Hyprland ignores the position an XWayland window asks for (a new float opens on the focused monitor; a pinned one follows workspace switches), so `hyprland.rs` places the overlay itself: it moves it to the game's workspace and Hyprland geometry on window events, on tracker changes, and every 2 s, through the IPC socket (not `hyprctl` processes). Meanwhile the egui builder keeps its opening geometry. The overlay is resizable on Linux, because a fixed-size X11 window gets min = max size hints that block Hyprland's resize.
- XWayland with `force_zero_scaling` lays out monitors differently from Hyprland, so don't place the overlay by monitor guesses: follow the game window.

## Rules from GGG's terms (hard constraints)

- Never read or write game memory, inject code, or inspect network packets.
- Never automate input, with one exception the user approved: the price check hotkey sends one Ctrl+C to the game (`overlay::keys`) to copy the hovered item, the same key the player would press. Nothing else is ever sent. One user keypress may trigger at most one action that reaches the server.
- Show GGG's required notice somewhere visible: "This product isn't affiliated with or endorsed by Grinding Gear Games in any way."
- The overlay only displays information. It must not play the game for the user.
- Don't put OAuth tokens or secrets in logs or the repo. Store tokens in the OS keyring.

## Known issues

- **eframe 0.38 API**: the app trait method is `fn ui(&mut self, ui: &mut egui::Ui, frame)`, not the older `update(ctx, ..)`. Panels use `.show(ui, ..)`.
- **Linux/Wayland**: the dev machine runs Hyprland. Wayland won't let an app place a window globally or force always-on-top. On Linux, PoE 2 runs through Proton on XWayland, so while the overlay is on, `main` picks winit's X11 backend and the whole app runs on XWayland (restart to change).

## Commands

- `cargo run`: launch the app.
- `cargo clippy --all-targets`: lint. Keep it free of warnings.
- `cargo test`: run tests. Test the core logic (log and item parsing, rate limiter) with fixtures, without the UI.
