#!/bin/bash
# Installs the Beat Saber songs web manager for the current user (no root).
# Run on the headset as the desktop user: ./beat-saber-songs-install.sh
set -euo pipefail

source_dir=$(cd "$(dirname "$0")" && pwd)
prefix="$HOME/.local/share/frame-shell"
units="$HOME/.config/systemd/user"

install -Dm755 "$source_dir/beat-saber-songs" "$prefix/bin/beat-saber-songs"
install -Dm644 "$source_dir/beat-saber-songs.service" "$units/beat-saber-songs.service"
systemctl --user daemon-reload

echo "Installed $prefix/bin/beat-saber-songs and $units/beat-saber-songs.service."
echo "Start it from Monado > Services, or: systemctl --user start beat-saber-songs"
