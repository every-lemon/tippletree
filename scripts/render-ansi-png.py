#!/usr/bin/env python3
"""Render a TUI ANSI capture (docs/screenshots/*.ansi) into a PNG for the README.

Usage:
    scripts/render-ansi-png.py docs/screenshots/welcome.ansi docs/screenshots/welcome.png

The captures come from `part/tui/tests/snapshot_render.rs` and hold truecolor
SGR sequences, one cell per column. Needs Pillow and a DejaVu Sans Mono font.
"""
from __future__ import annotations

import re
import sys
from pathlib import Path

from PIL import Image, ImageDraw, ImageFont

DEFAULT_FG = (208, 208, 216)
DEFAULT_BG = (17, 17, 27)
FONT_PATHS = [
    "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
    "/usr/share/fonts/truetype/dejavu/DejaVuSansMono-Bold.ttf",
]
FONT_SIZE = 18
CELL_W = 11
CELL_H = 22
PADDING = 12

SGR = re.compile(r"\x1b\[([0-9;]*)m")

XTERM16 = [
    (0, 0, 0),
    (205, 49, 49),
    (13, 188, 121),
    (229, 229, 16),
    (36, 114, 200),
    (188, 63, 188),
    (17, 168, 205),
    (229, 229, 229),
    (102, 102, 102),
    (241, 76, 76),
    (23, 207, 137),
    (245, 245, 67),
    (59, 142, 234),
    (214, 112, 214),
    (41, 184, 219),
    (229, 229, 229),
]


def indexed(index: int) -> tuple[int, int, int]:
    if index < 16:
        return XTERM16[index]
    if index < 232:
        index -= 16
        levels = [0, 95, 135, 175, 215, 255]
        return (levels[index // 36], levels[(index // 6) % 6], levels[index % 6])
    level = 8 + (index - 232) * 10
    return (level, level, level)


def parse_row(text: str) -> list[tuple[str, tuple[int, int, int], tuple[int, int, int], bool]]:
    cells: list[tuple[str, tuple[int, int, int], tuple[int, int, int], bool]] = []
    fg, bg, bold = DEFAULT_FG, DEFAULT_BG, False
    position = 0
    for match in SGR.finditer(text):
        for ch in text[position : match.start()]:
            cells.append((ch, fg, bg, bold))
        position = match.end()
        codes = [code for code in match.group(1).split(";") if code != ""] or ["0"]
        index = 0
        while index < len(codes):
            code = int(codes[index])
            if code == 0:
                fg, bg, bold = DEFAULT_FG, DEFAULT_BG, False
            elif code == 1:
                bold = True
            elif code == 22:
                bold = False
            elif code in (38, 48) and index + 1 < len(codes):
                mode = int(codes[index + 1])
                if mode == 2 and index + 4 < len(codes):
                    color = tuple(int(value) for value in codes[index + 2 : index + 5])
                    index += 4
                elif mode == 5 and index + 2 < len(codes):
                    color = indexed(int(codes[index + 2]))
                    index += 2
                else:
                    color = None
                if color is not None:
                    if code == 38:
                        fg = color
                    else:
                        bg = color
            index += 1
    for ch in text[position:]:
        cells.append((ch, fg, bg, bold))
    return cells


def render(source: Path, target: Path) -> None:
    rows = [parse_row(line.rstrip("\n")) for line in source.read_text().splitlines()]
    columns = max((len(row) for row in rows), default=1)
    width = columns * CELL_W + PADDING * 2
    height = len(rows) * CELL_H + PADDING * 2
    image = Image.new("RGB", (width, height), DEFAULT_BG)
    draw = ImageDraw.Draw(image)
    fonts = {}
    for bold in (False, True):
        path = FONT_PATHS[1] if bold else FONT_PATHS[0]
        fonts[bold] = ImageFont.truetype(path, FONT_SIZE)
    for row_index, row in enumerate(rows):
        y = PADDING + row_index * CELL_H
        for column_index, (ch, fg, bg, bold) in enumerate(row):
            x = PADDING + column_index * CELL_W
            if bg != DEFAULT_BG:
                draw.rectangle([x, y, x + CELL_W - 1, y + CELL_H - 1], fill=bg)
            if ch.strip():
                draw.text((x, y + 2), ch, font=fonts[bold], fill=fg)
    target.parent.mkdir(parents=True, exist_ok=True)
    image.save(target)


def main(argv: list[str]) -> int:
    if len(argv) != 3:
        print(__doc__, file=sys.stderr)
        return 2
    render(Path(argv[1]), Path(argv[2]))
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv))
