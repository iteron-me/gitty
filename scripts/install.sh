#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
APP_SRC="$ROOT_DIR/dist/Gitty.app"
APP_DST="/Applications/Gitty.app"
CLI_DIR="$HOME/.local/bin"
CLI_DST="$CLI_DIR/gitty"

if [[ ! -d "$APP_SRC" ]]; then
    echo "Gitty.app not found in dist/; building first..."
    "$ROOT_DIR/scripts/bundle_macos.sh"
fi

# Clean up previous JetDiff install if present
rm -rf /Applications/JetDiff.app "$CLI_DIR/jdiff"

echo "==> Installing Gitty.app to $APP_DST..."
rm -rf "$APP_DST"
cp -R "$APP_SRC" "$APP_DST"

echo "==> Installing gitty CLI to $CLI_DST..."
mkdir -p "$CLI_DIR"
ln -sf "$APP_DST/Contents/Resources/bin/gitty" "$CLI_DST"

echo "Done! Verify with:"
echo "  open -a Gitty"
echo "  gitty ."
if [[ ":$PATH:" != *":$CLI_DIR:"* ]]; then
    echo ""
    echo "Note: Add ~/.local/bin to your PATH (e.g. in ~/.zshrc):"
    echo "  export PATH=\"\$HOME/.local/bin:\$PATH\""
fi
