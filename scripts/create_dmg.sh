#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

if [[ -n "${VERSION:-}" ]]; then
    APP_VERSION="${VERSION#v}"
else
    APP_VERSION="$(awk '/^\[workspace\.package\]/{in_pkg=1;next} /^\[/{in_pkg=0} in_pkg && /^version[[:space:]]*=/{gsub(/["[:space:]]/, "", $3); print $3; exit}' "$ROOT_DIR/Cargo.toml")"
fi
APP_VERSION="${APP_VERSION:-0.1.0}"

RAW_ARCH="${ARCH:-$(uname -m)}"
case "$RAW_ARCH" in
    arm64|aarch64)
        DMG_ARCH="arm64"
        ;;
    x86_64)
        DMG_ARCH="x86_64"
        ;;
    *)
        DMG_ARCH="$RAW_ARCH"
        ;;
esac

DIST_DIR="$ROOT_DIR/dist"
APP_DIR="$DIST_DIR/Gitty.app"

if [[ "${1:-}" == "--build" || ! -d "$APP_DIR" ]]; then
    VERSION="$APP_VERSION" "$ROOT_DIR/scripts/bundle_macos.sh"
fi

DMG_NAME="Gitty-v${APP_VERSION}-macos-${DMG_ARCH}.dmg"
DMG_PATH="$DIST_DIR/$DMG_NAME"
SHA_PATH="${DMG_PATH}.sha256"

STAGING_DIR="$(mktemp -d "${TMPDIR:-/tmp}/gitty-dmg.XXXXXX")"
cleanup() {
    rm -rf "$STAGING_DIR"
}
trap cleanup EXIT

echo "==> Preparing DMG staging directory..."
ditto "$APP_DIR" "$STAGING_DIR/Gitty.app"
ln -s /Applications "$STAGING_DIR/Applications"

rm -f "$DMG_PATH" "$SHA_PATH"

echo "==> Creating $DMG_NAME..."
# Retry hdiutil a few times to guard against occasional macOS CI resource-busy hiccups
attempt=1
until hdiutil create \
    -volname "Gitty" \
    -srcfolder "$STAGING_DIR" \
    -ov \
    -format UDZO \
    -imagekey zlib-level=9 \
    "$DMG_PATH"; do
    if [[ $attempt -ge 3 ]]; then
        echo "ERROR: hdiutil create failed after $attempt attempts" >&2
        exit 1
    fi
    attempt=$((attempt + 1))
    echo "hdiutil busy, retrying ($attempt/3)..."
    sleep 3
done

(
    cd "$DIST_DIR"
    shasum -a 256 "$DMG_NAME" > "${DMG_NAME}.sha256"
)

echo "==> DMG created successfully:"
ls -lh "$DMG_PATH" "$SHA_PATH"
cat "$SHA_PATH"
