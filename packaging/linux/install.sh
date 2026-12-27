#!/bin/sh
# Installs hoodedlay for the current user: the binary, an app icon and a
# desktop entry, under ~/.local. No root needed.
#
#   ./install.sh              install, or update an existing install
#   ./install.sh --uninstall  remove those files (your settings and run
#                             history in ~/.config and ~/.local/share stay)
#
# Set PREFIX to install somewhere other than ~/.local.

set -eu

PREFIX="${PREFIX:-$HOME/.local}"
DATA="${XDG_DATA_HOME:-$PREFIX/share}"
BIN="$PREFIX/bin/hoodedlay"
ICON="$DATA/icons/hicolor/scalable/apps/hoodedlay.svg"
DESKTOP="$DATA/applications/hoodedlay.desktop"
LICENSES="$DATA/licenses/hoodedlay"
HERE="$(cd "$(dirname "$0")" && pwd)"

refresh() {
    if command -v update-desktop-database >/dev/null 2>&1; then
        update-desktop-database -q "$DATA/applications" 2>/dev/null || true
    fi
    if command -v gtk-update-icon-cache >/dev/null 2>&1; then
        gtk-update-icon-cache -q -t "$DATA/icons/hicolor" 2>/dev/null || true
    fi
}

if [ "${1:-}" = "--uninstall" ]; then
    rm -f "$BIN" "$ICON" "$DESKTOP"
    rm -rf "$LICENSES"
    refresh
    echo "hoodedlay removed. Your settings and run history were kept:"
    echo "  ${XDG_CONFIG_HOME:-$HOME/.config}/hoodedlay and $DATA/hoodedlay"
    exit 0
fi

if [ ! -f "$HERE/hoodedlay" ]; then
    echo "error: run this from the extracted hoodedlay folder (no ./hoodedlay next to it)" >&2
    exit 1
fi

install -Dm755 "$HERE/hoodedlay" "$BIN"
install -Dm644 "$HERE/hoodedlay.svg" "$ICON"
if [ -d "$HERE/licenses" ]; then
    mkdir -p "$LICENSES"
    cp "$HERE"/licenses/* "$LICENSES/"
fi

mkdir -p "$(dirname "$DESKTOP")"
# Exec uses the full path: launchers often don't have ~/.local/bin on PATH.
cat > "$DESKTOP" <<ENTRY
[Desktop Entry]
Type=Application
Name=hoodedlay
GenericName=Path of Exile 2 companion
Comment=Price check, run tracker and themes for Path of Exile 2
Exec=$BIN
Icon=hoodedlay
Terminal=false
Categories=Game;
Keywords=poe;poe2;path of exile;price;trade;
StartupWMClass=hoodedlay
ENTRY

refresh
echo "hoodedlay installed:"
echo "  binary   $BIN"
echo "  launcher $DESKTOP"
case ":$PATH:" in
    *":$PREFIX/bin:"*) ;;
    *) echo "note: $PREFIX/bin isn't on your PATH; the launcher works, but to run 'hoodedlay' from a terminal add it to PATH." ;;
esac
