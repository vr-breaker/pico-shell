#!/bin/bash
# Install the root-owned Frame Shell network privacy guard and its boot service.
# Run from this repository (or a copy of the scripts/ directory) on the headset.
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)

sudo install -Dm755 "$here/frame-shell-network-guard" /data/frame-shell/bin/frame-shell-network-guard
sudo install -Dm644 "$here/frame-shell-network-guard.service" /etc/systemd/system/frame-shell-network-guard.service
sudo systemctl daemon-reload
sudo systemctl enable --now frame-shell-network-guard.service

echo "Frame Shell network privacy guard installed."
echo "Toggle it in Settings -> Privacy, or run:"
echo "  sudo /data/frame-shell/bin/frame-shell-network-guard status"
