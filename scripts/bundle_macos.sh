#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

export PATH="$HOME/.cargo/bin:$PATH"

# Resolve version from VERSION env var (stripping leading 'v') or root Cargo.toml
if [[ -n "${VERSION:-}" ]]; then
    APP_VERSION="${VERSION#v}"
else
    APP_VERSION="$(awk '/^\[workspace\.package\]/{in_pkg=1;next} /^\[/{in_pkg=0} in_pkg && /^version[[:space:]]*=/{gsub(/["[:space:]]/, "", $3); print $3; exit}' "$ROOT_DIR/Cargo.toml")"
fi
APP_VERSION="${APP_VERSION:-0.1.0}"
BUNDLE_VERSION="${BUILD_NUMBER:-$APP_VERSION}"

if [[ -n "${CARGO_TARGET:-}" ]]; then
    echo "==> Building Gitty v${APP_VERSION} (release, target=${CARGO_TARGET})..."
    cargo build --release --target "$CARGO_TARGET" --bin gitty-gui --bin gitty
    BIN_DIR="$ROOT_DIR/target/$CARGO_TARGET/release"
else
    echo "==> Building Gitty v${APP_VERSION} (release)..."
    cargo build --release --bin gitty-gui --bin gitty
    BIN_DIR="$ROOT_DIR/target/release"
fi

DIST_DIR="$ROOT_DIR/dist"
APP_DIR="$DIST_DIR/Gitty.app"
CONTENTS="$APP_DIR/Contents"
MACOS="$CONTENTS/MacOS"
RESOURCES="$CONTENTS/Resources"

rm -rf "$APP_DIR" "$DIST_DIR/JetDiff.app" "$DIST_DIR/jdiff"
mkdir -p "$MACOS" "$RESOURCES/bin"

cp "$BIN_DIR/gitty-gui" "$MACOS/Gitty"
cp "$BIN_DIR/gitty" "$RESOURCES/bin/gitty"
cp "$BIN_DIR/gitty" "$DIST_DIR/gitty"

# Generate minimalist, SDF-antialiased macOS AppIcon.icns for Gitty:
# Subtle split obsidian squircle + bold luminous sapphire-to-emerald Git Branch/Diff emblem.
ICONSET="$DIST_DIR/AppIcon.iconset"
rm -rf "$ICONSET"
mkdir -p "$ICONSET"

python3 - "$ICONSET" <<'PY'
import sys, os, struct, zlib, math

out_dir = sys.argv[1]

def write_png(path, width, height, rgba_bytes):
    def chunk(tag, data):
        return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", zlib.crc32(tag + data) & 0xffffffff)
    raw = bytearray()
    stride = width * 4
    for y in range(height):
        raw.append(0)
        raw.extend(rgba_bytes[y*stride:(y+1)*stride])
    ihdr = struct.pack(">IIBBBBB", width, height, 8, 6, 0, 0, 0)
    png = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", ihdr) + chunk(b"IDAT", zlib.compress(bytes(raw), 9)) + chunk(b"IEND", b"")
    with open(path, "wb") as f:
        f.write(png)

def clamp01(v):
    return 0.0 if v < 0.0 else (1.0 if v > 1.0 else v)

def smoothstep(e0, e1, x):
    t = clamp01((x - e0) / (e1 - e0))
    return t * t * (3.0 - 2.0 * t)

def lerp(a, b, t):
    return a + (b - a) * t

def dist_segment(px, py, ax, ay, bx, by):
    vx, vy = bx - ax, by - ay
    wx, wy = px - ax, py - ay
    c1 = wx * vx + wy * vy
    if c1 <= 0.0:
        return math.hypot(px - ax, py - ay), 0.0
    c2 = vx * vx + vy * vy
    if c2 <= c1:
        return math.hypot(px - bx, py - by), 1.0
    u = c1 / c2
    return math.hypot(px - (ax + u * vx), py - (ay + u * vy)), u

# Pre-sample smooth cubic Bezier curve from left stem (0.34, 0.66) -> right branch node (0.66, 0.37)
CURVE_PTS = []
p0, p1, p2, p3 = (0.34, 0.67), (0.34, 0.45), (0.66, 0.60), (0.66, 0.37)
N_SEG = 28
for i in range(N_SEG + 1):
    t = i / float(N_SEG)
    mt = 1.0 - t
    cx = mt**3 * p0[0] + 3 * mt**2 * t * p1[0] + 3 * mt * t**2 * p2[0] + t**3 * p3[0]
    cy = mt**3 * p0[1] + 3 * mt**2 * t * p1[1] + 3 * mt * t**2 * p2[1] + t**3 * p3[1]
    CURVE_PTS.append((cx, cy, t))

def render_icon(size):
    buf = bytearray(size * size * 4)
    # Standard macOS Big Sur / Sequoia icon safe inset (~10% padding) + superellipse corner
    pad = size * 0.095
    inner_min = pad
    inner_max = size - pad
    inner_w = inner_max - inner_min
    r_corner = inner_w * 0.225
    aa = 1.35 / inner_w

    # Icon mark geometry in normalized [0, 1] space inside squircle
    lx, rx = 0.34, 0.66
    top_y, bot_y, r_y = 0.28, 0.72, 0.37
    stroke_r = 0.046
    node_outer = 0.102
    node_inner = 0.044

    # Palette (RGB)
    blue_top = (108, 174, 255)
    blue_bot = (59, 125, 248)
    green_hi = (88, 232, 148)
    green_lo = (44, 186, 108)

    for y in range(size):
        for x in range(size):
            # Squircle SDF
            qcx = max(inner_min + r_corner, min(x + 0.5, inner_max - r_corner))
            qcy = max(inner_min + r_corner, min(y + 0.5, inner_max - r_corner))
            sdist = math.hypot((x + 0.5) - qcx, (y + 0.5) - qcy) - r_corner
            if sdist > 1.2:
                continue
            squircle_a = clamp01(0.85 - sdist)

            nx = ((x + 0.5) - inner_min) / inner_w
            ny = ((y + 0.5) - inner_min) / inner_w

            # Base obsidian gradient with subtle side-by-side split surface
            bg_t = clamp01(ny)
            if nx < 0.5:
                r = lerp(28.0, 17.0, bg_t)
                g = lerp(34.0, 21.0, bg_t)
                b = lerp(49.0, 31.0, bg_t)
            else:
                r = lerp(21.0, 13.0, bg_t)
                g = lerp(26.0, 16.0, bg_t)
                b = lerp(36.0, 23.0, bg_t)

            # Soft radial ambient glow behind blue & green nodes
            g_blue = math.exp(-((nx - lx)**2 + (ny - 0.45)**2) / 0.16) * 0.22
            g_green = math.exp(-((nx - rx)**2 + (ny - r_y)**2) / 0.14) * 0.22
            r += 58.0 * g_blue + 34.0 * g_green
            g += 118.0 * g_blue + 175.0 * g_green
            b += 240.0 * g_blue + 108.0 * g_green

            # Subtle center vertical hairline (side-by-side diff split)
            seam = 1.0 - smoothstep(0.0, aa * 1.4, abs(nx - 0.5))
            if seam > 0.0:
                r = lerp(r, 64.0, seam * 0.35)
                g = lerp(g, 74.0, seam * 0.35)
                b = lerp(b, 96.0, seam * 0.35)

            # Subtle top inner rim light
            rim_px = -sdist
            if rim_px < size * 0.016:
                rim = 1.0 - smoothstep(0.0, size * 0.016, rim_px)
                hi = lerp(0.55, 0.18, bg_t)
                r = lerp(r, 118.0, rim * hi)
                g = lerp(g, 134.0, rim * hi)
                b = lerp(b, 170.0, rim * hi)

            # 1) Curved branch ribbon (sapphire -> emerald gradient)
            min_cd = 1e9
            best_u = 0.0
            for i in range(N_SEG):
                ax, ay, t0 = CURVE_PTS[i]
                bx, by, t1 = CURVE_PTS[i + 1]
                d, u = dist_segment(nx, ny, ax, ay, bx, by)
                if d < min_cd:
                    min_cd = d
                    best_u = t0 + (t1 - t0) * u

            curve_cov = 1.0 - smoothstep(stroke_r - aa, stroke_r + aa, min_cd)
            if curve_cov > 0.0:
                ct = smoothstep(0.12, 0.88, best_u)
                cr = lerp(blue_bot[0], green_hi[0], ct)
                cg = lerp(blue_bot[1], green_hi[1], ct)
                cb = lerp(blue_bot[2], green_hi[2], ct)
                r = lerp(r, cr, curve_cov)
                g = lerp(g, cg, curve_cov)
                b = lerp(b, cb, curve_cov)

            # 2) Left vertical stem (sapphire gradient)
            stem_d, stem_u = dist_segment(nx, ny, lx, top_y, lx, bot_y)
            stem_cov = 1.0 - smoothstep(stroke_r - aa, stroke_r + aa, stem_d)
            if stem_cov > 0.0:
                sr = lerp(blue_top[0], blue_bot[0], stem_u)
                sg = lerp(blue_top[1], blue_bot[1], stem_u)
                sb = lerp(blue_top[2], blue_bot[2], stem_u)
                r = lerp(r, sr, stem_cov)
                g = lerp(g, sg, stem_cov)
                b = lerp(b, sb, stem_cov)

            # 3) Three crisp glowing commit rings (left-top blue, left-bottom blue, right emerald)
            nodes = [
                (lx, top_y, blue_top),
                (lx, bot_y, blue_bot),
                (rx, r_y, green_hi),
            ]
            for cx_n, cy_n, col in nodes:
                nd = math.hypot(nx - cx_n, ny - cy_n)
                outer_cov = 1.0 - smoothstep(node_outer - aa, node_outer + aa, nd)
                if outer_cov > 0.0:
                    # Slight glossy top highlight inside ring
                    gloss = clamp01((cy_n - ny) / node_outer * 0.5 + 0.5)
                    nr = lerp(col[0] * 0.88, min(255.0, col[0] * 1.12), gloss)
                    ng = lerp(col[1] * 0.88, min(255.0, col[1] * 1.12), gloss)
                    nb = lerp(col[2] * 0.88, min(255.0, col[2] * 1.12), gloss)
                    r = lerp(r, nr, outer_cov)
                    g = lerp(g, ng, outer_cov)
                    b = lerp(b, nb, outer_cov)
                hole_cov = 1.0 - smoothstep(node_inner - aa, node_inner + aa, nd)
                if hole_cov > 0.0:
                    # Deep obsidian hollow core for unmistakable Git node crispness
                    r = lerp(r, 17.0, hole_cov)
                    g = lerp(g, 21.0, hole_cov)
                    b = lerp(b, 30.0, hole_cov)

            idx = (y * size + x) * 4
            buf[idx] = int(clamp01(r / 255.0) * 255)
            buf[idx + 1] = int(clamp01(g / 255.0) * 255)
            buf[idx + 2] = int(clamp01(b / 255.0) * 255)
            buf[idx + 3] = int(squircle_a * 255)
    return buf

sizes = [
    ("icon_16x16.png", 16),
    ("icon_16x16@2x.png", 32),
    ("icon_32x32.png", 32),
    ("icon_32x32@2x.png", 64),
    ("icon_128x128.png", 128),
    ("icon_128x128@2x.png", 256),
    ("icon_256x256.png", 256),
    ("icon_256x256@2x.png", 512),
    ("icon_512x512.png", 512),
]
for name, sz in sizes:
    write_png(os.path.join(out_dir, name), sz, sz, render_icon(sz))
PY

iconutil -c icns "$ICONSET" -o "$RESOURCES/AppIcon.icns"
rm -rf "$ICONSET"

cat > "$CONTENTS/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleDevelopmentRegion</key>
    <string>en</string>
    <key>CFBundleDisplayName</key>
    <string>Gitty</string>
    <key>CFBundleExecutable</key>
    <string>Gitty</string>
    <key>CFBundleIconFile</key>
    <string>AppIcon</string>
    <key>CFBundleIdentifier</key>
    <string>dev.gitty.app</string>
    <key>CFBundleInfoDictionaryVersion</key>
    <string>6.0</string>
    <key>CFBundleName</key>
    <string>Gitty</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleShortVersionString</key>
    <string>${APP_VERSION}</string>
    <key>CFBundleVersion</key>
    <string>${BUNDLE_VERSION}</string>
    <key>LSMinimumSystemVersion</key>
    <string>13.0</string>
    <key>NSHighResolutionCapable</key>
    <true/>
    <key>NSSupportsAutomaticGraphicsSwitching</key>
    <true/>
</dict>
</plist>
PLIST

chmod +x "$MACOS/Gitty" "$RESOURCES/bin/gitty" "$DIST_DIR/gitty"
codesign --force --deep --sign - "$APP_DIR" >/dev/null 2>&1 || true

echo "==> Bundle created: $APP_DIR"
du -sh "$APP_DIR" "$MACOS/Gitty" "$RESOURCES/bin/gitty"
