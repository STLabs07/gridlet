#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")" && pwd)"
BIN_SRC="$ROOT/target/release/gridlet"

if [[ ! -x "$BIN_SRC" ]]; then
    echo "Building release binary..."
    (cd "$ROOT" && cargo build --release)
fi

mkdir -p "$HOME/.local/bin" \
         "$HOME/.local/share/applications" \
         "$HOME/.local/share/icons/hicolor/scalable/apps" \
         "$HOME/.local/share/icons/hicolor/256x256/apps" \
         "$HOME/Desktop"

cp "$BIN_SRC" "$HOME/.local/bin/.gridlet.new"
chmod +x "$HOME/.local/bin/.gridlet.new"
mv -f "$HOME/.local/bin/.gridlet.new" "$HOME/.local/bin/gridlet"
cp "$ROOT/assets/gridlet.svg" "$HOME/.local/share/icons/hicolor/scalable/apps/gridlet.svg"
cp "$ROOT/assets/gridlet.png" "$HOME/.local/share/icons/hicolor/256x256/apps/gridlet.png"

sed "s|^Exec=.*|Exec=$HOME/.local/bin/gridlet %F|" \
    "$ROOT/assets/gridlet.desktop" > "$HOME/.local/share/applications/gridlet.desktop"
chmod +x "$HOME/.local/share/applications/gridlet.desktop"

# Real clickable Desktop icon with absolute icon path for instant Cinnamon display
sed -e "s|^Exec=.*|Exec=$HOME/.local/bin/gridlet %F|" \
    -e "s|^Icon=.*|Icon=$HOME/.local/share/icons/hicolor/256x256/apps/gridlet.png|" \
    "$ROOT/assets/gridlet.desktop" > "$HOME/Desktop/Gridlet.desktop"
chmod +x "$HOME/Desktop/Gridlet.desktop"

if command -v gio >/dev/null 2>&1; then
    gio set "$HOME/Desktop/Gridlet.desktop" metadata::trusted true 2>/dev/null || true
fi
if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database "$HOME/.local/share/applications" || true
fi
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -f -t "$HOME/.local/share/icons/hicolor" 2>/dev/null || true
fi

echo "Installed Gridlet:"
echo "  Binary:   $HOME/.local/bin/gridlet"
echo "  Menu:     $HOME/.local/share/applications/gridlet.desktop (Office -> Gridlet)"
echo "  Desktop:  $HOME/Desktop/Gridlet.desktop"
echo "  Icons:    gridlet.svg + 256x256 gridlet.png"
