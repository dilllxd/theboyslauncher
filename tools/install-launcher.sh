#!/usr/bin/env bash
# Installs a downloaded AppImage for this user only. No network access or sudo.
set -euo pipefail
test "$#" = 1 || { echo "Usage: bash tools/install-launcher.sh path/to/launcher.AppImage" >&2; exit 2; }
src=$(realpath "$1")
test -f "$src"
dest="$HOME/.local/opt/theboyslauncher"
mkdir -p "$dest" "$HOME/.local/share/applications"
cp -- "$src" "$dest/TheBoysLauncher.AppImage"
chmod 755 "$dest/TheBoysLauncher.AppImage"
cat > "$HOME/.local/share/applications/theboyslauncher.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=TheBoysLauncher
Exec="$dest/TheBoysLauncher.AppImage"
Terminal=false
Categories=Game;
EOF
echo "Installed for your account. Use Settings to uninstall. Packs and worlds are kept."
