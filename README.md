# hoodedlay

A companion app for Path of Exile 2, written in Rust with [egui](https://github.com/emilk/egui). Runs on Windows and Linux.

## Features

- **Price check**: copy an item in game with Ctrl+C, then press *Check clipboard*. The app parses the item, builds a trade search you can adjust, and shows the cheapest listings. It makes one search per click, within the trade site's rate limits.
- **Runs**: reads the game's `Client.txt` log and splits your play into sessions and runs (maps, campaign zones). It times each run, pausing in hideouts, in towns and while you're AFK, and lets you note what dropped and what it was worth. History is kept even after the log is cleared.
- **Themes**: five base styles (Iron, Grimoire, Sakura, Ember, Parchment), each with its own colours, fonts and background. You can customise any of them.
- **Account login** (optional): OAuth with your PoE account, for account features.

## Download

Prebuilt binaries for Linux and Windows are on the [Releases](https://github.com/hakkabaka/hoodedlay/releases) page. Every change merged into `main` publishes a new release.

**Linux**: extract the archive, then run the installer. It puts the app in `~/.local/bin` and adds it to your app launcher. No root is needed.

```sh
tar xzf hoodedlay-linux-x86_64.tar.gz
./hoodedlay-linux-x86_64/install.sh              # install, or update
./hoodedlay-linux-x86_64/install.sh --uninstall  # remove (keeps your settings and history)
```

**Windows**: extract the zip and run `hoodedlay.exe`.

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

On Linux these are `~/.config`, `~/.local/share` and `~/.cache`. On Windows they're under `%APPDATA%` and `%LOCALAPPDATA%`.

## Development

```sh
cargo test                     # unit tests
cargo clippy --all-targets     # lint, kept warning-free
cargo test live -- --ignored   # live trade-site check (real requests)
```

## Fair play

hoodedlay only reads the game's log file and the clipboard. It never reads game memory, injects code, inspects network traffic or automates input.

This product isn't affiliated with or endorsed by Grinding Gear Games in any way.

## Credits

Bundled fonts (IBM Plex, Cinzel, EB Garamond, Nunito, Pirata One, Alegreya, IM Fell English) are under the SIL Open Font License 1.1. The licences are in `assets/fonts/`.
