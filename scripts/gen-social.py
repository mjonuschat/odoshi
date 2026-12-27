# /// script
# requires-python = ">=3.11"
# dependencies = ["fonttools", "brotli"]
# ///
"""Writes .github/social-preview.png (1280x640), the image GitHub shows when the repository is
shared: the mark, the name, five buffer segments and a tagline, in the colours and fonts of the
web pages. Upload the PNG by hand under Settings > Social preview; GitHub has no API for it.

Run `uv run scripts/gen-social.py`; it needs `rsvg-convert`.
"""

import re
import subprocess
from pathlib import Path

from fontTools.pens.svgPathPen import SVGPathPen
from fontTools.ttLib import TTFont
from fontTools.varLib.instancer import instantiateVariableFont

ROOT = Path(__file__).resolve().parent.parent
W, H = 1280, 640
BG, INK, MUTED, EMBER, LINE = "#07080A", "#F1F2F4", "#9B9DA1", "#FF6A2B", "#2A2C31"
NAME = "odoshi"
LINES = ["Klipper-first firmware", "for the BIQU Panda Bamboo Feeder"]
TILE, GAP = 232, 64


def load(name, weight=None):
    font = TTFont(ROOT / "web" / "src" / "fonts" / name)
    if weight:
        font = instantiateVariableFont(font, {"wght": weight})
    return font


def outline(font, text, size):
    """The text as SVG paths with its baseline at 0, and its width."""
    glyphs, cmap, hmtx = font.getGlyphSet(), font.getBestCmap(), font["hmtx"]
    scale = size / font["head"].unitsPerEm
    x, parts = 0.0, []
    for char in text:
        glyph = cmap[ord(char)]
        pen = SVGPathPen(glyphs, ntos=lambda v: f"{v:.1f}".rstrip("0").rstrip("."))
        glyphs[glyph].draw(pen)
        if commands := pen.getCommands():
            parts.append(
                f'<path transform="translate({x:.1f} 0) scale({scale:.5f} {-scale:.5f})" d="{commands}"/>'
            )
        x += hmtx[glyph][0] * scale
    return "".join(parts), x


def mark():
    """The large form of the mark, without the small one that it swaps in at icon sizes."""
    source = (ROOT / "web" / "logo" / "odoshi-mark.svg").read_text()
    big = re.search(r'<g class="big">(.*?)</g>', source, re.DOTALL)
    if big is None:
        raise SystemExit("the mark has no large form")
    return f'<rect width="64" height="64" fill="{EMBER}"/>{big.group(1)}'


def main():
    name, name_width = outline(load("archivo-title.woff2"), NAME, 168)
    text = load("archivo-text.woff2", 400)

    left = (W - TILE - GAP - name_width) / 2
    top = 112
    word = left + TILE + GAP
    gap = 10
    segment = (name_width - 4 * gap) / 5
    segments = "".join(
        f'<rect x="{word + i * (segment + gap):.1f}" y="{top + TILE - 30}" width="{segment:.1f}" '
        f'height="14" fill="{EMBER if i < 3 else LINE}"/>'
        for i in range(5)
    )
    tagline = ""
    for row, line in enumerate(LINES):
        paths, width = outline(text, line, 44)
        tagline += f'<g transform="translate({(W - width) / 2:.1f} {455 + row * 62})">{paths}</g>'

    svg = f"""<svg xmlns="http://www.w3.org/2000/svg" width="{W}" height="{H}" viewBox="0 0 {W} {H}">
  <rect width="{W}" height="{H}" fill="{BG}"/>
  <svg x="{left:.1f}" y="{top}" width="{TILE}" height="{TILE}" viewBox="0 0 64 64">{mark()}</svg>
  <g transform="translate({word:.1f} {top + 160})" fill="{INK}">{name}</g>
  {segments}
  <g fill="{MUTED}">{tagline}</g>
</svg>"""

    out = ROOT / ".github" / "social-preview.png"
    subprocess.run(
        ["rsvg-convert", "-w", str(W), "-h", str(H), "-o", str(out)],
        input=svg.encode(),
        check=True,
    )
    print(out)


if __name__ == "__main__":
    main()
