#!/usr/bin/env python3
"""Generate deterministic SAIO PNG, ICO, and ICNS icons using only Python stdlib.

The transparent, single-color paths in `assets/icons/saio.svg` are the source.
The rasterizer supports absolute M, L, Q and Z commands with 4x supersampling.
"""

from __future__ import annotations

import math
import re
import struct
import xml.etree.ElementTree as ET
import zlib
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
OUT_DIR = ROOT / "assets" / "icons"


def read_design() -> tuple[tuple[int, ...], list[list[tuple[float, float]]]]:
    root = ET.parse(OUT_DIR / "saio.svg").getroot()
    color = bytes.fromhex(root.attrib["fill"].removeprefix("#"))
    if len(color) != 3 or root.attrib["viewBox"] != "0 0 512 512":
        raise ValueError("Expected a 512x512 SVG with a solid RGB fill")
    polygons = []
    for path in root.findall("{http://www.w3.org/2000/svg}path"):
        points = []
        for command, arguments in re.findall(r"([A-Za-z])([^A-Za-z]*)", path.attrib["d"]):
            values = [float(v) for v in arguments.replace(",", " ").split()]
            if command in ("M", "L") and len(values) == 2:
                points.append((values[0], values[1]))
            elif command == "Q" and len(values) == 4:
                x0, y0 = points[-1]
                cx, cy, x1, y1 = values
                for step in range(1, 33):
                    t = step / 32
                    u = 1 - t
                    points.append((
                        u*u*x0 + 2*u*t*cx + t*t*x1,
                        u*u*y0 + 2*u*t*cy + t*t*y1,
                    ))
            elif command == "Z" and not values:
                points.append(points[0])
            else:
                raise ValueError(f"Unsupported SVG path command: {command}")
        polygons.append(points)
    if not polygons:
        raise ValueError("Expected SVG paths")
    return tuple(color), polygons


def render_rgba(size: int, *, fit_to_canvas: bool = False) -> bytes:
    """Rasterize the SVG paths on a 4x4 sample grid, preserving transparent gaps."""
    color, polygons = read_design()
    if fit_to_canvas:
        xs, ys = zip(*(point for polygon in polygons for point in polygon))
        width, height = max(xs) - min(xs), max(ys) - min(ys)
        extent = max(width, height)
        left = min(xs) - (extent - width) / 2
        top = min(ys) - (extent - height) / 2
        polygons = [
            [((x - left) * 512 / extent, (y - top) * 512 / extent) for x, y in polygon]
            for polygon in polygons
        ]
    samples = 4
    scale = 512 / (size * samples)
    edges = [(a, b) for points in polygons for a, b in zip(points, points[1:])]
    raw = bytearray()
    for py in range(size):
        coverage = [0] * size
        for sy in range(samples):
            y = (py * samples + sy + 0.5) * scale
            crossings = sorted(
                x0 + (y - y0) * (x1 - x0) / (y1 - y0)
                for (x0, y0), (x1, y1) in edges
                if (y0 > y) != (y1 > y)
            )
            for left, right in zip(crossings[::2], crossings[1::2]):
                start = max(0, math.ceil(left / scale - 0.5))
                end = min(size * samples, math.ceil(right / scale - 0.5))
                for sx in range(start, end):
                    coverage[sx // samples] += 1
        raw.append(0)  # PNG filter type 0 (None)
        for count in coverage:
            alpha = (count * 255 + samples * samples // 2) // (samples * samples)
            raw.extend((*color, alpha) if alpha else (0, 0, 0, 0))
    return bytes(raw)


def png_chunk(chunk_type: bytes, data: bytes) -> bytes:
    crc = zlib.crc32(chunk_type + data) & 0xFFFFFFFF
    return struct.pack(">I", len(data)) + chunk_type + data + struct.pack(">I", crc)


def encode_png(size: int, *, fit_to_canvas: bool = False) -> bytes:
    raw = render_rgba(size, fit_to_canvas=fit_to_canvas)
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

    ico_bytes = encode_ico([
        (s, encode_png(s, fit_to_canvas=True)) for s in (16, 32, 48, 64, 128, 256)
    ])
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
