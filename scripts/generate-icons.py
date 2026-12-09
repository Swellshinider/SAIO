#!/usr/bin/env python3
"""Generate deterministic SAIO PNG, ICO, and ICNS icon assets using only Python stdlib.

This script mirrors `assets/icons/saio.svg` with 4x supersampling so packaging assets can be
regenerated reproducibly without external imaging dependencies.
"""

from __future__ import annotations

import math
import struct
import zlib
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
OUT_DIR = ROOT / "assets" / "icons"


def clamp(v: float, lo: float = 0.0, hi: float = 1.0) -> float:
    return lo if v < lo else (hi if v > hi else v)


def smoothstep(edge0: float, edge1: float, x: float) -> float:
    t = clamp((x - edge0) / (edge1 - edge0))
    return t * t * (3.0 - 2.0 * t)


def blend(dst: tuple[float, float, float, float], src: tuple[float, float, float, float]) -> tuple[float, float, float, float]:
    sr, sg, sb, sa = src
    if sa <= 0.0:
        return dst
    dr, dg, db, da = dst
    out_a = sa + da * (1.0 - sa)
    if out_a <= 1e-6:
        return (0.0, 0.0, 0.0, 0.0)
    r = (sr * sa + dr * da * (1.0 - sa)) / out_a
    g = (sg * sa + dg * da * (1.0 - sa)) / out_a
    b = (sb * sa + db * da * (1.0 - sa)) / out_a
    return (r, g, b, out_a)


def sd_rounded_rect(x: float, y: float, cx: float, cy: float, hx: float, hy: float, r: float) -> float:
    qx = abs(x - cx) - (hx - r)
    qy = abs(y - cy) - (hy - r)
    dx = max(qx, 0.0)
    dy = max(qy, 0.0)
    return math.hypot(dx, dy) + min(max(qx, qy), 0.0) - r


def sd_segment(px: float, py: float, ax: float, ay: float, bx: float, by: float) -> float:
    pax = px - ax
    pay = py - ay
    bax = bx - ax
    bay = by - ay
    denom = bax * bax + bay * bay
    h = clamp((pax * bax + pay * bay) / denom) if denom > 0.0 else 0.0
    return math.hypot(pax - bax * h, pay - bay * h)


SEGMENTS = [
    (256.0, 136.0, 152.0, 338.0),
    (256.0, 136.0, 360.0, 338.0),
    (152.0, 338.0, 360.0, 338.0),
    (256.0, 136.0, 256.0, 262.0),
    (152.0, 338.0, 256.0, 262.0),
    (360.0, 338.0, 256.0, 262.0),
]


def sample_icon(x: float, y: float, aa: float) -> tuple[float, float, float, float]:
    """Evaluate icon color in 512x512 virtual coordinates."""
    col = (0.0, 0.0, 0.0, 0.0)

    # Background rounded squircle + border
    d_bg = sd_rounded_rect(x, y, 256.0, 256.0, 232.0, 232.0, 108.0)
    t = clamp((x + y) / 1024.0)
    bg_r = (0x1E * (1.0 - t) + 0x13 * t) / 255.0
    bg_g = (0x22 * (1.0 - t) + 0x16 * t) / 255.0
    bg_b = (0x2B * (1.0 - t) + 0x1C * t) / 255.0
    fill_a = 1.0 - smoothstep(-aa, aa, d_bg)
    if fill_a > 0.0:
        col = blend(col, (bg_r, bg_g, bg_b, fill_a))

    d_border = abs(d_bg) - 5.0
    border_a = 1.0 - smoothstep(-aa, aa, d_border)
    if border_a > 0.0:
        col = blend(col, (0x2F / 255.0, 0x36 / 255.0, 0x45 / 255.0, border_a))

    # Orchestration links
    d_line = min(sd_segment(x, y, ax, ay, bx, by) for ax, ay, bx, by in SEGMENTS) - 13.0
    line_a = (1.0 - smoothstep(-aa, aa, d_line)) * 0.92
    if line_a > 0.0:
        col = blend(col, (0x5B / 255.0, 0x8F / 255.0, 0xF9 / 255.0, line_a))

    # Top accent node (gradient)
    d_top = math.hypot(x - 256.0, y - 136.0) - 40.0
    top_a = 1.0 - smoothstep(-aa, aa, d_top)
    if top_a > 0.0:
        gt = clamp((x - 216.0 + y - 96.0) / 160.0)
        tr = (0x6F * (1.0 - gt) + 0x3E * gt) / 255.0
        tg = (0xA3 * (1.0 - gt) + 0x74 * gt) / 255.0
        tb = (0xFF * (1.0 - gt) + 0xE6 * gt) / 255.0
        col = blend(col, (tr, tg, tb, top_a))

    # Bottom-left and bottom-right nodes
    for nx, ny in ((152.0, 338.0), (360.0, 338.0)):
        d_node = math.hypot(x - nx, y - ny) - 38.0
        na = 1.0 - smoothstep(-aa, aa, d_node)
        if na > 0.0:
            col = blend(col, (0x4E / 255.0, 0x82 / 255.0, 0xEE / 255.0, na))

    # Central hub outer ring + fill + core dot
    d_hub_outer = math.hypot(x - 256.0, y - 262.0) - 52.0
    hub_outer_a = 1.0 - smoothstep(-aa, aa, d_hub_outer)
    if hub_outer_a > 0.0:
        col = blend(col, (0x3E / 255.0, 0x74 / 255.0, 0xE6 / 255.0, hub_outer_a))

    d_hub_inner = math.hypot(x - 256.0, y - 262.0) - 40.0
    hub_inner_a = 1.0 - smoothstep(-aa, aa, d_hub_inner)
    if hub_inner_a > 0.0:
        col = blend(col, (0xE8 / 255.0, 0xEE / 255.0, 0xF9 / 255.0, hub_inner_a))

    d_core = math.hypot(x - 256.0, y - 262.0) - 18.0
    core_a = 1.0 - smoothstep(-aa, aa, d_core)
    if core_a > 0.0:
        col = blend(col, (0x3E / 255.0, 0x74 / 255.0, 0xE6 / 255.0, core_a))

    return col


def render_rgba(size: int) -> bytes:
    """Render a size x size RGBA image using 2x2 stratified supersampling."""
    scale = 512.0 / size
    aa = max(scale * 0.65, 0.75)
    offsets = (0.25, 0.75)
    raw = bytearray()
    for py in range(size):
        raw.append(0)  # PNG filter type 0 (None)
        for px in range(size):
            r = g = b = a = 0.0
            for oy in offsets:
                vy = (py + oy) * scale
                for ox in offsets:
                    vx = (px + ox) * scale
                    sr, sg, sb, sa = sample_icon(vx, vy, aa)
                    r += sr * sa
                    g += sg * sa
                    b += sb * sa
                    a += sa
            a *= 0.25
            if a > 1e-6:
                inv = 0.25 / a
                raw.append(int(clamp(r * inv) * 255.0 + 0.5))
                raw.append(int(clamp(g * inv) * 255.0 + 0.5))
                raw.append(int(clamp(b * inv) * 255.0 + 0.5))
                raw.append(int(clamp(a) * 255.0 + 0.5))
            else:
                raw.extend((0, 0, 0, 0))
    return bytes(raw)


def png_chunk(chunk_type: bytes, data: bytes) -> bytes:
    crc = zlib.crc32(chunk_type + data) & 0xFFFFFFFF
    return struct.pack(">I", len(data)) + chunk_type + data + struct.pack(">I", crc)


def encode_png(size: int) -> bytes:
    raw = render_rgba(size)
    ihdr = struct.pack(">IIBBBBB", size, size, 8, 6, 0, 0, 0)
    idat = zlib.compress(raw, level=9)
    return (
        b"\x89PNG\r\n\x1a\n"
        + png_chunk(b"IHDR", ihdr)
        + png_chunk(b"IDAT", idat)
        + png_chunk(b"IEND", b"")
    )


def encode_ico(entries: list[tuple[int, bytes]]) -> bytes:
    header = struct.pack("<HHH", 0, 1, len(entries))
    offset = 6 + 16 * len(entries)
    directory = bytearray()
    payload = bytearray()
    for size, png_bytes in entries:
        dim = 0 if size >= 256 else size
        directory.extend(
            struct.pack("<BBBBHHII", dim, dim, 0, 0, 1, 32, len(png_bytes), offset)
        )
        payload.extend(png_bytes)
        offset += len(png_bytes)
    return header + bytes(directory) + bytes(payload)


def encode_icns(entries: list[tuple[bytes, bytes]]) -> bytes:
    body = bytearray()
    for ostype, png_bytes in entries:
        body.extend(ostype)
        body.extend(struct.pack(">I", 8 + len(png_bytes)))
        body.extend(png_bytes)
    return b"icns" + struct.pack(">I", 8 + len(body)) + bytes(body)


def main() -> None:
    OUT_DIR.mkdir(parents=True, exist_ok=True)
    sizes = [16, 32, 48, 64, 128, 256, 512]
    pngs = {size: encode_png(size) for size in sizes}

    for size in (128, 256, 512):
        (OUT_DIR / f"saio-{size}.png").write_bytes(pngs[size])

    ico_bytes = encode_ico([(s, pngs[s]) for s in (16, 32, 48, 64, 128, 256)])
    (OUT_DIR / "saio.ico").write_bytes(ico_bytes)

    icns_bytes = encode_icns(
        [
            (b"icp4", pngs[16]),
            (b"icp5", pngs[32]),
            (b"icp6", pngs[64]),
            (b"ic07", pngs[128]),
            (b"ic08", pngs[256]),
            (b"ic09", pngs[512]),
        ]
    )
    (OUT_DIR / "saio.icns").write_bytes(icns_bytes)
    print(f"Generated SAIO icons in {OUT_DIR}")


if __name__ == "__main__":
    main()
