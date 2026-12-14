"""The UI's fonts in frontend/assets: the brand's variable fonts (brand/variable/) with only the part
of each axis the UI draws in. Archivo at widths 62% to 80% (style.css uses 62, 70 and 80), every
weight from 400 to 700; Martian Mono from 400 to 500. Only the glyphs their characters reach
through the features a browser applies by itself: the UI asks for none of the others (fractions,
superscripts, alternates), and their glyphs were 9 KB of the 67. A change names the files anew
(.vN), since assets are cached forever. Needs python3 with fonttools and brotli."""

from io import BytesIO
from pathlib import Path

from fontTools.subset import Options, Subsetter
from fontTools.ttLib import TTFont
from fontTools.varLib import instancer

BRAND = Path(__file__).parent.parent / "brand" / "variable"
ASSETS = Path(__file__).parent / "assets"
# What HarfBuzz, so Chromium, applies to Latin text unless CSS asks for more.
FEATURES = ["ccmp", "locl", "rvrn", "calt", "clig", "liga", "rlig", "rclt", "kern", "mark", "mkmk"]

for source, limits, name in [
    ("archivo.woff2", {"wdth": (62, 80)}, "archivo.v3.woff2"),
    ("martian-mono.woff2", {"wght": (400, 500)}, "martian-mono.v3.woff2"),
]:
    instance = BytesIO()
    instancer.instantiateVariableFont(TTFont(BRAND / source), limits).save(instance)
    # Read back: the subsetter cannot take the instancer's font as it is in memory.
    font = TTFont(instance)
    options = Options(layout_features=FEATURES, name_IDs=["*"], notdef_outline=True)
    subsetter = Subsetter(options)
    subsetter.populate(unicodes=font.getBestCmap())
    subsetter.subset(font)
    font.flavor = "woff2"
    font.save(ASSETS / name)
