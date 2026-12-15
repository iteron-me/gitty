#!/usr/bin/env python3
"""Generate a multi-resolution Windows .ico matching Gitty's macOS AppIcon."""
import math
import os
import struct
import sys
import zlib


def clamp01(v: float) -> float:
    return 0.0 if v < 0.0 else (1.0 if v > 1.0 else v)


def smoothstep(e0: float, e1: float, x: float) -> float:
    t = clamp01((x - e0) / (e1 - e0))
    return t * t * (3.0 - 2.0 * t)


def lerp(a: float, b: float, t: float) -> float:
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


CURVE_PTS = []
p0, p1, p2, p3 = (0.34, 0.67), (0.34, 0.45), (0.66, 0.60), (0.66, 0.37)
N_SEG = 28
for i in range(N_SEG + 1):
    t = i / float(N_SEG)
    mt = 1.0 - t
    cx = mt**3 * p0[0] + 3 * mt**2 * t * p1[0] + 3 * mt * t**2 * p2[0] + t**3 * p3[0]
    cy = mt**3 * p0[1] + 3 * mt**2 * t * p1[1] + 3 * mt * t**2 * p2[1] + t**3 * p3[1]
    CURVE_PTS.append((cx, cy, t))


def render_icon(size: int) -> bytearray:
    buf = bytearray(size * size * 4)
    pad = size * 0.06
    inner_min = pad
    inner_max = size - pad
    inner_w = inner_max - inner_min
    r_corner = inner_w * 0.225
    aa = 1.35 / inner_w

    lx, rx = 0.34, 0.66
    top_y, bot_y, r_y = 0.28, 0.72, 0.37
    stroke_r = 0.048
    node_outer = 0.104
    node_inner = 0.044

    blue_top = (108, 174, 255)
    blue_bot = (59, 125, 248)
    green_hi = (88, 232, 148)

    for y in range(size):
        for x in range(size):
            qcx = max(inner_min + r_corner, min(x + 0.5, inner_max - r_corner))
            qcy = max(inner_min + r_corner, min(y + 0.5, inner_max - r_corner))
            sdist = math.hypot((x + 0.5) - qcx, (y + 0.5) - qcy) - r_corner
            if sdist > 1.2:
                continue
            squircle_a = clamp01(0.85 - sdist)

            nx = ((x + 0.5) - inner_min) / inner_w
            ny = ((y + 0.5) - inner_min) / inner_w

            bg_t = clamp01(ny)
            if nx < 0.5:
                r = lerp(28.0, 17.0, bg_t)
                g = lerp(34.0, 21.0, bg_t)
                b = lerp(49.0, 31.0, bg_t)
            else:
                r = lerp(21.0, 13.0, bg_t)
                g = lerp(26.0, 16.0, bg_t)
                b = lerp(36.0, 23.0, bg_t)

            g_blue = math.exp(-((nx - lx) ** 2 + (ny - 0.45) ** 2) / 0.16) * 0.22
            g_green = math.exp(-((nx - rx) ** 2 + (ny - r_y) ** 2) / 0.14) * 0.22
            r += 58.0 * g_blue + 34.0 * g_green
            g += 118.0 * g_blue + 175.0 * g_green
            b += 240.0 * g_blue + 108.0 * g_green

            seam = 1.0 - smoothstep(0.0, aa * 1.4, abs(nx - 0.5))
            if seam > 0.0:
                r = lerp(r, 64.0, seam * 0.35)
                g = lerp(g, 74.0, seam * 0.35)
                b = lerp(b, 96.0, seam * 0.35)

            rim_px = -sdist
            if rim_px < size * 0.016:
                rim = 1.0 - smoothstep(0.0, size * 0.016, rim_px)
                hi = lerp(0.55, 0.18, bg_t)
                r = lerp(r, 118.0, rim * hi)
                g = lerp(g, 134.0, rim * hi)
                b = lerp(b, 170.0, rim * hi)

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
                r = lerp(r, lerp(blue_bot[0], green_hi[0], ct), curve_cov)
                g = lerp(g, lerp(blue_bot[1], green_hi[1], ct), curve_cov)
                b = lerp(b, lerp(blue_bot[2], green_hi[2], ct), curve_cov)

            stem_d, stem_u = dist_segment(nx, ny, lx, top_y, lx, bot_y)
            stem_cov = 1.0 - smoothstep(stroke_r - aa, stroke_r + aa, stem_d)
            if stem_cov > 0.0:
                r = lerp(r, lerp(blue_top[0], blue_bot[0], stem_u), stem_cov)
                g = lerp(g, lerp(blue_top[1], blue_bot[1], stem_u), stem_cov)
                b = lerp(b, lerp(blue_top[2], blue_bot[2], stem_u), stem_cov)

            for cx_n, cy_n, col in (
                (lx, top_y, blue_top),
                (lx, bot_y, blue_bot),
                (rx, r_y, green_hi),
            ):
                nd = math.hypot(nx - cx_n, ny - cy_n)
                outer_cov = 1.0 - smoothstep(node_outer - aa, node_outer + aa, nd)
                if outer_cov > 0.0:
                    gloss = clamp01((cy_n - ny) / node_outer * 0.5 + 0.5)
                    r = lerp(r, lerp(col[0] * 0.88, min(255.0, col[0] * 1.12), gloss), outer_cov)
                    g = lerp(g, lerp(col[1] * 0.88, min(255.0, col[1] * 1.12), gloss), outer_cov)
                    b = lerp(b, lerp(col[2] * 0.88, min(255.0, col[2] * 1.12), gloss), outer_cov)
                hole_cov = 1.0 - smoothstep(node_inner - aa, node_inner + aa, nd)
                if hole_cov > 0.0:
                    r = lerp(r, 17.0, hole_cov)
                    g = lerp(g, 21.0, hole_cov)
                    b = lerp(b, 30.0, hole_cov)

            idx = (y * size + x) * 4
            buf[idx] = int(clamp01(r / 255.0) * 255)
            buf[idx + 1] = int(clamp01(g / 255.0) * 255)
            buf[idx + 2] = int(clamp01(b / 255.0) * 255)
            buf[idx + 3] = int(squircle_a * 255)
    return buf


def encode_png(width: int, height: int, rgba: bytearray) -> bytes:
    def chunk(tag: bytes, data: bytes) -> bytes:
        return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", zlib.crc32(tag + data) & 0xFFFFFFFF)

    raw = bytearray()
    stride = width * 4
    for y in range(height):
        raw.append(0)
        raw.extend(rgba[y * stride : (y + 1) * stride])
    ihdr = struct.pack(">IIBBBBB", width, height, 8, 6, 0, 0, 0)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", ihdr) + chunk(b"IDAT", zlib.compress(bytes(raw), 9)) + chunk(b"IEND", b"")


def write_ico(out_path: str, sizes=(16, 32, 48, 64, 128, 256)) -> None:
    images = [(sz, encode_png(sz, sz, render_icon(sz))) for sz in sizes]
    header = struct.pack("<HHH", 0, 1, len(images))
    offset = 6 + 16 * len(images)
    entries = bytearray()
    payload = bytearray()
    for sz, png in images:
        dim = 0 if sz >= 256 else sz
        entries.extend(struct.pack("<BBBBHHII", dim, dim, 0, 0, 1, 32, len(png), offset))
        payload.extend(png)
        offset += len(png)
    os.makedirs(os.path.dirname(os.path.abspath(out_path)), exist_ok=True)
    with open(out_path, "wb") as f:
        f.write(header + entries + payload)


if __name__ == "__main__":
    dest = sys.argv[1] if len(sys.argv) > 1 else "assets/icons/gitty.ico"
    write_ico(dest)
    print(f"Generated {dest} ({os.path.getsize(dest)} bytes)")
