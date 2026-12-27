# hoodedlay

A companion app for Path of Exile 2, written in Rust with [egui](https://github.com/emilk/egui), for **Linux on Wayland**.

## Supported systems

- **Linux with a Wayland compositor**, Hyprland first: the overlay sets itself up there with no configuration. The game runs through Proton on XWayland, and so does the overlay.
- Windows is no longer supported, and there are no Windows builds.

## Features

- **Price check**: copy an item in game with Ctrl+C, then press *Check clipboard*. The app parses the item, builds a trade search you can adjust, and shows the cheapest listings. It makes one search per click, within the trade site's rate limits.
- **Price summary**: see the lowest and median asking prices in the companion and overlay. Each currency and stack size has its own sample. These are up to ten fetched listings, not completed sales or a market-wide valuation.
- **Recent checks**: open *Price check → Recent* to restore an item, its filters, league, status and listings without another request. Up to 12 distinct successful checks stay in memory until you clear the list or exit. Use *Search* for fresh prices.
- **Runs**: reads the game's `Client.txt` log and splits your play into sessions and runs (maps, campaign zones). It times each run, pausing in hideouts, in towns and while you're AFK, and lets you note what dropped and what it was worth. History is kept even after the log is cleared.
- **Find runs**: search across sessions in *Runs → Find runs*. Combine words from an area, character, class and loot note, then filter for maps, deaths or recorded loot. Choose *Open* to jump to the matching row in its session.
- **Map stats**: open *Runs → Map stats* to compare maps by area level across all sessions or just the selected one. Rank by run count, median active time or loot per hour. The overlay compares your current time with the median for that map and level. The live map is excluded. Loot rates divide manually recorded amounts in one currency by all active time for that group, including runs without loot entries.
- **Themes**: five base styles (Iron, Grimoire, Sakura, Ember, Parchment), each with its own colours, fonts and background. You can customise any of them.
- **Account login** (optional): OAuth with your PoE account, for account features.

## In-game overlay

The overlay follows the game window. Clicks pass through to the game until you enter focus mode. You can change or clear each shortcut in **Settings → Overlay**. The overlay runs on XWayland, like the game. Restart the app after switching the overlay on or off.

| Default shortcut | Action |
|---|---|
| Ctrl+D | Check the hovered item. Press again on the same item to close the panel. |
| Ctrl+Shift+R | Show or hide the run timer. |
| Ctrl+Shift+H | Hide both panels. |
| Ctrl+Shift+E | Enter or leave focus mode to move, resize or close panels. Esc also exits focus mode. |

## Download

Prebuilt Linux binaries are on the [Releases](https://github.com/hakkabaka/hoodedlay/releases) page. Every change merged into `main` publishes a new release.

Extract the archive, then run the installer. It puts the app in `~/.local/bin` and adds it to your app launcher. No root is needed.

```sh
tar xzf hoodedlay-linux-x86_64.tar.gz
./hoodedlay-linux-x86_64/install.sh              # install, or update
./hoodedlay-linux-x86_64/install.sh --uninstall  # remove (keeps your settings and history)
```

## Build and run

Needs a recent stable Rust toolchain.

```sh
cargo run --release
```

The game log is found automatically in the usual Steam and standalone install locations. If yours is elsewhere, set it in the Runs tab or with `HOODEDLAY_CLIENT_LOG`.

### Optional: account login

Login is off unless these are set:

| Variable | |
|---|---|
| `HOODEDLAY_CLIENT_ID` | Your app's client ID from GGG |
| `HOODEDLAY_CONTACT` | Contact for the User-Agent GGG requires |
| `HOODEDLAY_REDIRECT_URI` | Default `http://127.0.0.1:8080/callback` |
| `HOODEDLAY_SCOPES` | Space-separated OAuth scopes |

Tokens are stored only in the OS keyring.

## Where your data lives

Nothing personal is stored in the project folder:

- Settings: `<config dir>/hoodedlay/settings.json`
- Run history: `<data dir>/hoodedlay/runs.sqlite`
- Trade data cache: `<cache dir>/hoodedlay/trade/`

These are `~/.config`, `~/.local/share` and `~/.cache` unless the XDG variables say otherwise.

## Development

```sh
cargo test                     # unit tests
cargo clippy --all-targets     # lint, kept warning-free
cargo test benchmark_heartbeat -- --ignored --nocapture  # compare routine run updates
cargo test live -- --ignored   # live trade-site check (real requests)
```

## Fair play

hoodedlay reads the game log and clipboard and tracks the game window's position. The price check shortcut sends one Ctrl+C to copy the hovered item. It sends no other input, never reads game memory, injects code or inspects network traffic.

This product isn't affiliated with or endorsed by Grinding Gear Games in any way.

## Credits

Bundled fonts (IBM Plex, Cinzel, EB Garamond, Nunito, Pirata One, Alegreya, IM Fell English) are under the SIL Open Font License 1.1. The licences are in `assets/fonts/`.
