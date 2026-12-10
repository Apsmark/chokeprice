#!/usr/bin/env python3
# SPDX-License-Identifier: MPL-2.0
"""Deterministic procedural isometric ASCII glyph atlas generator for Chokeprice.

Generates:
  - assets/glyphs/chokeprice_iso_atlas.png (512x64 RGBA, 8x2 grid of 64x32 tiles)
  - crates/client_bevy/src/atlas.rs (matching tile index constants)

Uses only the Python standard library so output bytes are bit-for-bit identical
across platforms without font rendering or anti-aliasing variance.
"""

from __future__ import annotations

import argparse
import struct
import sys
import zlib
from pathlib import Path

TILE_W = 64
TILE_H = 32
ATLAS_COLS = 8
ATLAS_ROWS = 2
ATLAS_W = TILE_W * ATLAS_COLS
ATLAS_H = TILE_H * ATLAS_ROWS

RGBA = tuple[int, int, int, int]

TRANSPARENT: RGBA = (0, 0, 0, 0)
GLYPH_OUTLINE: RGBA = (14, 10, 12, 255)

# Tile definitions in atlas index order (0..15).
TILE_CONSTANTS: list[tuple[str, int, str]] = [
    ("TILE_MARS_REGOLITH", 0, "Base Martian regolith terrain diamond."),
    ("TILE_BASALT_RIDGE", 1, "Dark volcanic basalt ridge terrain diamond."),
    ("TILE_IRON_SEAM", 2, "Oxidized hematite iron ore deposit diamond."),
    ("TILE_SILICON_VEIN", 3, "Pale quartz-slate silicon deposit diamond."),
    ("TILE_GEOTHERMAL_VENT", 4, "Glowing volcanic geothermal vent diamond."),
    ("TILE_CLAIMED_BORDER", 5, "Claimed territory diamond border overlay."),
    ("TILE_HOVER_HIGHLIGHT", 6, "Interactive hovered tile highlight diamond."),
    ("TILE_INVALID_HIGHLIGHT", 7, "Invalid placement warning highlight diamond."),
    ("TILE_GLYPH_EXTRACTOR", 8, "ASCII `#` glyph: Extractor structure."),
    ("TILE_GLYPH_CONDUIT", 9, "ASCII `=` glyph: Conduit structure."),
    ("TILE_GLYPH_PROCESSOR", 10, "ASCII `^` glyph: Processor structure."),
    ("TILE_GLYPH_EXPORT_HUB", 11, "ASCII `$` glyph: Export Hub structure."),
    ("TILE_GLYPH_STALLED_ALERT", 12, "ASCII `!` glyph: Stalled alert indicator."),
    ("TILE_GLYPH_PEER_CURSOR", 13, "ASCII `@` glyph: Peer cursor indicator."),
    ("TILE_GLYPH_RIVAL_CLAIM", 14, "ASCII `*` glyph: Rival claim indicator."),
    ("TILE_GLYPH_UNKNOWN", 15, "ASCII `?` glyph: Unknown/debug indicator."),
]

# Hand-authored 9x11 crisp pixel bitmaps scaled 2x (18x22) with a 2px dark outline (22x26),
# leaving 3px vertical margin inside each 64x32 tile and zero anti-aliasing blur.
GLYPH_BITMAPS: dict[int, tuple[RGBA, list[str]]] = {
    8: (
        (255, 209, 102, 255),  # '#' Extractor (warm gold)
        [
            ".XX...XX.",
            ".XX...XX.",
            "XXXXXXXXX",
            "XXXXXXXXX",
            ".XX...XX.",
            ".XX...XX.",
            ".XX...XX.",
            "XXXXXXXXX",
            "XXXXXXXXX",
            ".XX...XX.",
            ".XX...XX.",
        ],
    ),
    9: (
        (72, 219, 251, 255),  # '=' Conduit (electric cyan)
        [
            ".........",
            ".........",
            "XXXXXXXXX",
            "XXXXXXXXX",
            ".........",
            ".........",
            ".........",
            "XXXXXXXXX",
            "XXXXXXXXX",
            ".........",
            ".........",
        ],
    ),
    10: (
        (210, 168, 255, 255),  # '^' Processor (bright lavender)
        [
            ".........",
            "....X....",
            "...XXX...",
            "..XXXXX..",
            ".XXX.XXX.",
            "XXX...XXX",
            "XX.....XX",
            "XX.....XX",
            "XX.....XX",
            ".........",
            ".........",
        ],
    ),
    11: (
        (94, 252, 130, 255),  # '$' Export Hub (vivid emerald)
        [
            "....X....",
            ".XXXXXXX.",
            "XX..X..XX",
            "XX..X....",
            "XX..X....",
            ".XXXXXXX.",
            "....X..XX",
            "....X..XX",
            "XX..X..XX",
            ".XXXXXXX.",
            "....X....",
        ],
    ),
    12: (
        (255, 82, 82, 255),  # '!' Stalled Alert (bright crimson)
        [
            "...XXX...",
            "...XXX...",
            "...XXX...",
            "...XXX...",
            "...XXX...",
            "...XXX...",
            "...XXX...",
            ".........",
            ".........",
            "...XXX...",
            "...XXX...",
        ],
    ),
    13: (
        (255, 255, 255, 255),  # '@' Peer Cursor (crisp white)
        [
            "..XXXXX..",
            ".XX...XX.",
            "XX.....XX",
            "XX..XXXXX",
            "XX.XX..XX",
            "XX.XX..XX",
            "XX.XX..XX",
            "XX..XXXXX",
            "XX.......",
            ".XX...XX.",
            "..XXXXX..",
        ],
    ),
    14: (
        (255, 107, 157, 255),  # '*' Rival Claim (bright magenta)
        [
            ".........",
            "....X....",
            ".X..X..X.",
            "..X.X.X..",
            "...XXX...",
            "XXXXXXXXX",
            "...XXX...",
            "..X.X.X..",
            ".X..X..X.",
            "....X....",
            ".........",
        ],
    ),
    15: (
        (255, 238, 88, 255),  # '?' Unknown/Debug (bright yellow)
        [
            "..XXXXX..",
            ".XX...XX.",
            "XX.....XX",
            ".......XX",
            ".....XXX.",
            "....XX...",
            "....XX...",
            ".........",
            ".........",
            "....XX...",
            "....XX...",
        ],
    ),
}


def hash32(a: int, b: int, seed: int) -> int:
    """Deterministic integer hash (SplitMix-style bit mixer)."""
    h = (a * 374761393 + b * 668265263 + seed * 1442695041) & 0xFFFFFFFF
    h = ((h ^ (h >> 13)) * 1274126177) & 0xFFFFFFFF
    return h ^ (h >> 16)


def diamond_dist64(x: int, y: int) -> int:
    """Exact integer Manhattan distance to the 64x32 diamond center scaled by 2.

    Always odd; values < 64 lie strictly inside the diamond with exact gapless
    and overlap-free 2:1 isometric tessellation.
    """
    ix = abs(2 * x - (TILE_W - 1))
    iy = abs(2 * y - (TILE_H - 1))
    return ix + 2 * iy


def apply_bevel(
    x: int,
    y: int,
    dist: int,
    base: RGBA,
    rim_light: RGBA,
    rim_dark: RGBA,
) -> RGBA:
    """Apply subtle 1px isometric edge beveling (top-left lit, bottom-right shaded)."""
    if dist in (61, 63):
        if y < TILE_H // 2:
            return rim_light if x < TILE_W // 2 else blend_50(base, rim_light)
        return blend_50(base, rim_dark) if x < TILE_W // 2 else rim_dark
    return base


def blend_50(a: RGBA, b: RGBA) -> RGBA:
    return (
        (a[0] + b[0]) // 2,
        (a[1] + b[1]) // 2,
        (a[2] + b[2]) // 2,
        (a[3] + b[3]) // 2,
    )


def render_terrain_tile(index: int) -> list[list[RGBA]]:
    """Render one 64x32 terrain or overlay diamond tile."""
    pixels: list[list[RGBA]] = [[TRANSPARENT] * TILE_W for _ in range(TILE_H)]

    for y in range(TILE_H):
        for x in range(TILE_W):
            dist = diamond_dist64(x, y)
            if dist >= 64:
                continue

            h = hash32(x, y, index + 101)

            if index == 0:  # Mars Regolith
                palette = [
                    (104, 53, 37, 255),
                    (112, 58, 41, 255),
                    (118, 62, 44, 255),
                    (98, 49, 34, 255),
                ]
                color = palette[h & 3]
                if (h & 31) == 0:
                    color = (128, 69, 49, 255)
                elif (h & 31) == 1:
                    color = (88, 43, 30, 255)
                color = apply_bevel(
                    x,
                    y,
                    dist,
                    color,
                    (132, 72, 52, 255),
                    (78, 37, 25, 255),
                )

            elif index == 1:  # Basalt Ridge
                # Crisp two-facet volcanic ridge split diagonally down the center
                ridge_offset = (x - TILE_W // 2) + (y - TILE_H // 2) // 2
                if ridge_offset < -1:
                    color = (74, 70, 82, 255) if (h & 3) else (84, 80, 94, 255)
                elif ridge_offset > 1:
                    color = (48, 45, 54, 255) if (h & 3) else (41, 38, 47, 255)
                else:
                    color = (96, 91, 106, 255)
                if (h & 15) == 0:
                    color = (34, 31, 39, 255)
                color = apply_bevel(
                    x,
                    y,
                    dist,
                    color,
                    (106, 101, 118, 255),
                    (32, 29, 37, 255),
                )

            elif index == 2:  # Iron Seam
                color = (94, 44, 35, 255) if (h & 1) else (84, 38, 30, 255)
                # Oxidized hematite ore seams with slight natural step fractures
                wobble = ((x // 9) * 3 + (y // 5)) & 3
                band = (x + 2 * y + wobble) % 15
                if band in (3, 4) and dist < 53 and (h & 7) != 0:
                    color = (182, 86, 56, 255) if (h & 3) else (214, 114, 72, 255)
                elif band == 5 and dist < 53 and (h & 3) != 0:
                    color = (132, 58, 42, 255)
                elif (h & 15) == 0 and dist < 55:
                    color = (204, 102, 66, 255)
                color = apply_bevel(
                    x,
                    y,
                    dist,
                    color,
                    (146, 70, 52, 255),
                    (62, 26, 21, 255),
                )

            elif index == 3:  # Silicon Vein
                color = (58, 76, 84, 255) if (h & 1) else (51, 68, 76, 255)
                # Crystalline quartz-cyan veins running opposite to iron seams
                wobble = ((x // 8) * 3 - (y // 5)) & 3
                band = (x - 2 * y + wobble) % 15
                if band in (5, 6) and dist < 53 and (h & 7) != 0:
                    color = (126, 178, 192, 255) if (h & 3) else (172, 222, 232, 255)
                elif band == 7 and dist < 53 and (h & 3) != 0:
                    color = (86, 122, 134, 255)
                elif (h & 15) == 0 and dist < 55:
                    color = (160, 212, 224, 255)
                color = apply_bevel(
                    x,
                    y,
                    dist,
                    color,
                    (92, 122, 134, 255),
                    (36, 48, 55, 255),
                )

            elif index == 4:  # Geothermal Vent
                if dist < 13:
                    color = (255, 204, 77, 255) if (h & 3) else (255, 234, 148, 255)
                elif dist < 23:
                    color = (232, 110, 34, 255) if (h & 1) else (246, 142, 46, 255)
                elif dist < 33:
                    color = (146, 52, 26, 255) if (h & 1) else (118, 42, 24, 255)
                else:
                    color = (56, 44, 46, 255) if (h & 1) else (48, 38, 40, 255)
                color = apply_bevel(
                    x,
                    y,
                    dist,
                    color,
                    (92, 70, 68, 255),
                    (34, 24, 26, 255),
                )

            elif index == 5:  # Claimed Territory Border
                if dist in (61, 63):
                    color = (56, 224, 198, 255)
                elif dist in (57, 59):
                    color = (30, 132, 118, 210)
                else:
                    color = TRANSPARENT

            elif index == 6:  # Hover Highlight Diamond
                if dist in (61, 63):
                    color = (255, 236, 130, 255)
                elif dist in (57, 59):
                    color = (255, 208, 72, 230)
                else:
                    color = (255, 224, 102, 46)

            elif index == 7:  # Invalid Placement Highlight
                if dist in (61, 63):
                    color = (255, 76, 92, 255)
                elif dist in (57, 59):
                    color = (214, 42, 58, 230)
                elif ((x + y) & 3) == 0:
                    color = (255, 68, 82, 110)
                else:
                    color = (255, 52, 68, 56)

            else:
                color = TRANSPARENT

            pixels[y][x] = color

    return pixels


def render_glyph_tile(index: int) -> list[list[RGBA]]:
    """Render one 64x32 transparent tile with a crisp centered upright ASCII glyph."""
    fg_color, rows = GLYPH_BITMAPS[index]
    scale = 2
    grid_h = len(rows)
    grid_w = len(rows[0])
    glyph_w = grid_w * scale
    glyph_h = grid_h * scale
    origin_x = (TILE_W - glyph_w) // 2
    origin_y = (TILE_H - glyph_h) // 2

    mask = [[False] * TILE_W for _ in range(TILE_H)]
    for gy, row in enumerate(rows):
        for gx, ch in enumerate(row):
            if ch != "X":
                continue
            for sy in range(scale):
                for sx in range(scale):
                    px = origin_x + gx * scale + sx
                    py = origin_y + gy * scale + sy
                    mask[py][px] = True

    pixels: list[list[RGBA]] = [[TRANSPARENT] * TILE_W for _ in range(TILE_H)]

    # 2px solid dark outline halo for unmistakable legibility on any Martian terrain.
    outline_radius = 2
    for y in range(TILE_H):
        for x in range(TILE_W):
            if mask[y][x]:
                pixels[y][x] = fg_color
                continue
            has_neighbor = False
            for dy in range(-outline_radius, outline_radius + 1):
                ny = y + dy
                if ny < 0 or ny >= TILE_H:
                    continue
                for dx in range(-outline_radius, outline_radius + 1):
                    if dx * dx + dy * dy > 5:  # Rounded 2px kernel (excludes far corners)
                        continue
                    nx = x + dx
                    if 0 <= nx < TILE_W and mask[ny][nx]:
                        has_neighbor = True
                        break
                if has_neighbor:
                    break
            if has_neighbor:
                pixels[y][x] = GLYPH_OUTLINE

    return pixels


def build_atlas_rgba() -> bytes:
    """Assemble the complete 512x64 RGBA pixel buffer."""
    canvas: list[list[RGBA]] = [[TRANSPARENT] * ATLAS_W for _ in range(ATLAS_H)]

    for tile_idx in range(ATLAS_COLS * ATLAS_ROWS):
        tile_pixels = (
            render_terrain_tile(tile_idx)
            if tile_idx < 8
            else render_glyph_tile(tile_idx)
        )
        col = tile_idx % ATLAS_COLS
        row = tile_idx // ATLAS_COLS
        ox = col * TILE_W
        oy = row * TILE_H
        for y in range(TILE_H):
            for x in range(TILE_W):
                canvas[oy + y][ox + x] = tile_pixels[y][x]

    raw = bytearray()
    for y in range(ATLAS_H):
        raw.append(0)  # PNG filter type 0 (None)
        for r, g, b, a in canvas[y]:
            raw.extend((r, g, b, a))
    return bytes(raw)


def png_chunk(chunk_type: bytes, data: bytes) -> bytes:
    crc = zlib.crc32(chunk_type + data) & 0xFFFFFFFF
    return struct.pack(">I", len(data)) + chunk_type + data + struct.pack(">I", crc)


def encode_png_rgba(width: int, height: int, scanlines: bytes) -> bytes:
    """Encode raw filtered RGBA scanlines as a deterministic PNG byte stream."""
    signature = b"\x89PNG\r\n\x1a\n"
    ihdr = struct.pack(">IIBBBBB", width, height, 8, 6, 0, 0, 0)
    idat = zlib.compress(scanlines, level=9)
    return (
        signature
        + png_chunk(b"IHDR", ihdr)
        + png_chunk(b"IDAT", idat)
        + png_chunk(b"IEND", b"")
    )


def generate_atlas_rs() -> str:
    """Generate crates/client_bevy/src/atlas.rs matching the atlas layout."""
    lines: list[str] = [
        "// SPDX-License-Identifier: MPL-2.0",
        "//! Tile atlas layout and index constants generated by `tools/gen_atlas.py`.",
        "//!",
        "//! Do not hand-edit tile indices; regenerate with `python3 tools/gen_atlas.py`.",
        "",
        "// Generated catalog exposes all atlas indices ahead of later gameplay sessions.",
        "#![allow(dead_code)]",
        "",
        '/// Relative asset path loaded by Bevy\'s `AssetServer`.',
        'pub const ATLAS_ASSET_PATH: &str = "glyphs/chokeprice_iso_atlas.png";',
        "",
        "/// Individual isometric tile width in pixels.",
        f"pub const TILE_WIDTH_PX: f32 = {TILE_W}.0;",
        "/// Individual isometric tile height in pixels.",
        f"pub const TILE_HEIGHT_PX: f32 = {TILE_H}.0;",
        "/// Number of columns in the tile atlas.",
        f"pub const ATLAS_COLUMNS: u32 = {ATLAS_COLS};",
        "/// Number of rows in the tile atlas.",
        f"pub const ATLAS_ROWS: u32 = {ATLAS_ROWS};",
        "/// Total atlas width in pixels.",
        f"pub const ATLAS_WIDTH_PX: u32 = {ATLAS_W};",
        "/// Total atlas height in pixels.",
        f"pub const ATLAS_HEIGHT_PX: u32 = {ATLAS_H};",
        "",
    ]

    for const_name, idx, doc in TILE_CONSTANTS:
        lines.append(f"/// {doc}")
        lines.append(f"pub const {const_name}: u32 = {idx};")

    lines.append("")
    return "\n".join(lines)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--check",
        action="store_true",
        help="Verify generated files match current disk contents without writing.",
    )
    args = parser.parse_args()

    repo_root = Path(__file__).resolve().parent.parent
    png_path = repo_root / "assets" / "glyphs" / "chokeprice_iso_atlas.png"
    rs_path = repo_root / "crates" / "client_bevy" / "src" / "atlas.rs"

    png_bytes = encode_png_rgba(ATLAS_W, ATLAS_H, build_atlas_rgba())
    rs_text = generate_atlas_rs()
    rs_bytes = rs_text.encode("utf-8")

    if args.check:
        ok = True
        if not png_path.exists() or png_path.read_bytes() != png_bytes:
            print(f"OUT OF DATE: {png_path}", file=sys.stderr)
            ok = False
        if not rs_path.exists() or rs_path.read_bytes() != rs_bytes:
            print(f"OUT OF DATE: {rs_path}", file=sys.stderr)
            ok = False
        return 0 if ok else 1

    png_path.parent.mkdir(parents=True, exist_ok=True)
    png_path.write_bytes(png_bytes)
    rs_path.parent.mkdir(parents=True, exist_ok=True)
    rs_path.write_bytes(rs_bytes)

    print(
        f"Wrote {png_path.relative_to(repo_root)} ({ATLAS_W}x{ATLAS_H}, {len(png_bytes)} bytes)"
    )
    print(f"Wrote {rs_path.relative_to(repo_root)} ({len(rs_bytes)} bytes)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
