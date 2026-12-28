"""Makes every font file, and all the code that depends on which fonts they are, from fonts.toml and variable/:

- fonts/ (not in git): the guide's, as Typst can draw them. It reads no woff2, and draws only a variable font's
  default instance, so each width of the text font the guide uses is a family of its own.
- frontend/assets/ and site/assets/fonts/: what browsers load, <role>.<hash>.woff2. Each has only the part of the axes
  fonts.toml names, and only the glyphs a browser reaches by itself. They are cached forever, so the hash of what they
  hold is in their name. Their licenses travel with them.
- the blocks between "fonts.py" marks in frontend/style.css, frontend/index.html and site/index.html, which load them.
- frontend/src/font.rs: how wide the run graph's task names and group titles are.

Needs python3.11 with fonttools and brotli. build.sh runs it."""

import re
import shutil
import tomllib
from hashlib import sha256
from io import BytesIO
from pathlib import Path

from fontTools.subset import Options, Subsetter
from fontTools.ttLib import TTFont
from fontTools.varLib import instancer

BRAND = Path(__file__).resolve().parent
REPO = BRAND.parent
FONTS = tomllib.loads((BRAND / "fonts.toml").read_text())
WIDTHS = FONTS["text"]["widths"]
WEIGHTS = {400: "Regular", 500: "Medium", 600: "SemiBold", 700: "Bold"}
# What browsers fall back to while a font loads.
FALLBACK = {
    "hero": "system-ui, sans-serif",
    "text": "system-ui, sans-serif",
    "mono": "ui-monospace, monospace",
}
VARIABLE = {"hero": "--hero", "text": "--font", "mono": "--mono"}
# Fetched with the page. The hero font is not: only windows and the settings page use it, and a browser opens six
# connections to the boss, which the rest of a first load fills. The homepage opens with a headline.
UI_PRELOAD = ("text", "mono")
SITE_PRELOAD = ("hero", "text", "mono")
# What HarfBuzz, so Chromium, applies to Latin text unless CSS asks for more.
FEATURES = ["ccmp", "locl", "rvrn", "calt", "clig", "liga", "rlig", "rclt", "kern", "mark", "mkmk"]
# The guide's cuts of the text font: family, optical size, width and weights. "Small" is for labels.
GUIDE = [
    *((f"Text {width}", 17, width, (400,)) for width in WIDTHS.values()),
    (f"Text {WIDTHS['label']}", 17, WIDTHS["label"], (500,)),
    (f"Text {WIDTHS['copy']}", 17, WIDTHS["copy"], (600, 700)),
    (f"Text Small {WIDTHS['narrow']}", 12, WIDTHS["narrow"], (500,)),
    (f"Text Small {WIDTHS['copy']}", 12, WIDTHS["copy"], (600,)),
]


def cut(role: str, axes: dict) -> TTFont:
    """The role's font, limited to `axes`: those it has, since not every font has them all."""
    source = BRAND / "variable" / f"{FONTS[role]['source']}.woff2"
    # Without the time it was made, the same font is the same file, under the same name.
    font = TTFont(source, recalcTimestamp=False)
    if "fvar" not in font:
        return font
    has = {axis.axisTag for axis in font["fvar"].axes}
    limits = {tag: tuple(v) if isinstance(v, list) else v for tag, v in axes.items() if tag in has}
    made = BytesIO()
    instancer.instantiateVariableFont(font, limits).save(made)
    # Read back: the subsetter cannot take the instancer's font as it is in memory.
    return TTFont(made, recalcTimestamp=False)


def for_guide(font: TTFont, family: str, weight: int) -> None:
    font.flavor = None
    style = WEIGHTS[weight]
    names = font["name"]
    for typographic in (16, 17, 25):
        names.removeNames(nameID=typographic)
    file = f"{family.replace(' ', '')}-{style}"
    for name_id, name in ((1, family), (2, style), (4, f"{family} {style}"), (6, file)):
        names.setName(name, name_id, 3, 1, 0x409)
    font["OS/2"].usWeightClass = weight
    font.save(BRAND / "fonts" / f"{file}.ttf")


def for_browsers(role: str) -> tuple[str, str, bytes]:
    """The role's file name, its @font-face (with {url} for where it is) and what the file holds."""
    font = cut(role, FONTS[role]["axes"])
    subsetter = Subsetter(Options(layout_features=FEATURES, name_IDs=["*"], notdef_outline=True))
    subsetter.populate(unicodes=font.getBestCmap())
    subsetter.subset(font)
    font.flavor = "woff2"
    made = BytesIO()
    font.save(made)
    name = f"{role}.{sha256(made.getvalue()).hexdigest()[:16]}.woff2"

    axes = {a.axisTag: a for a in font["fvar"].axes} if "fvar" in font else {}
    weight = f"{font['OS/2'].usWeightClass}"
    if "wght" in axes:
        weight = f"{axes['wght'].minValue:g} {axes['wght'].maxValue:g}"
    face = [
        f'font-family: "{FONTS[role]["family"]}";',
        f'src: url("{{url}}/{name}") format("woff2");',
        f"font-weight: {weight};",
    ]
    if "wdth" in axes:
        face.append(f"font-stretch: {axes['wdth'].minValue:g}% {axes['wdth'].maxValue:g}%;")
    face.append("font-display: swap;")
    return name, "\n".join(["@font-face {", *(f"    {line}" for line in face), "}"]), made.getvalue()


def css(faces: dict[str, str], url: str) -> str:
    """Every @font-face, then the variables the rest of the CSS names fonts and widths by."""
    stretch = FONTS["text"]["axes"].get("wdth", [100, 100])
    variables = [f'{VARIABLE[role]}: "{FONTS[role]["family"]}", {FALLBACK[role]};' for role in FONTS]
    variables += [f"--{use}: {w}%;" for use, w in WIDTHS.items() if stretch[0] <= w <= stretch[-1]]
    root = "\n".join([":root {", *(f"    {line}" for line in variables), "}"])
    return "\n\n".join([*(face.replace("{url}", url) for face in faces.values()), root])


def preloads(names: dict[str, str], roles: tuple[str, ...], url: str) -> str:
    link = '<link rel="preload" href="{}/{}" as="font" type="font/woff2" crossorigin>'
    return "\n".join(link.format(url, names[role]) for role in roles)


def fill(path: Path, what: str, text: str) -> None:
    """Replaces the lines between `path`'s marks "fonts.py: <what>" and "fonts.py: end", which stay."""
    start = rf"(?P<indent>[ ]*)(?P<start>\S+ fonts\.py: {what}\b[^\n]*\n)"
    marks = re.compile(rf"{start}.*?(?P<end>[^\n]*fonts\.py: end)", re.DOTALL)
    page = path.read_text()
    [found] = marks.finditer(page)
    lines = "".join(f"{found['indent']}{line}".rstrip() + "\n" for line in text.splitlines())
    filled = found["indent"] + found["start"] + lines + found["end"]
    path.write_text(page[: found.start()] + filled + page[found.end() :])


def put(directory: Path, files: dict[str, bytes]) -> None:
    """The fonts and their licenses in `directory`, in place of the ones there."""
    directory.mkdir(parents=True, exist_ok=True)
    for role in FONTS:
        for old in directory.glob(f"{role}.*.woff2"):
            old.unlink()
        (directory / f"{role}-OFL.txt").write_bytes(
            (BRAND / "variable" / f"{FONTS[role]['source']}-OFL.txt").read_bytes()
        )
    for name, held in files.items():
        (directory / name).write_bytes(held)


def graph_widths() -> str:
    """font.rs: how wide the run graph's text is, as .task-name and .group-label in style.css draw it."""
    mono = cut("mono", FONTS["mono"]["axes"])
    glyphs = mono.getBestCmap()
    # One width for all, or a name's length would not be a count of its characters.
    [advance] = {mono["hmtx"][glyphs[c]][0] for c in range(32, 127)}
    px, weight = 15, 600
    font = cut("text", {"opsz": px, "wdth": WIDTHS["label"], "wght": weight})
    em, glyphs = font["head"].unitsPerEm, font.getBestCmap()
    widths = [f"{font['hmtx'][glyphs[c]][0] * px / em:.2f}" for c in range(32, 127)]
    rows = "\n".join("    " + ", ".join(widths[i : i + 12]) + "," for i in range(0, len(widths), 12))
    return f"""//! Made by brand/fonts.py: change brand/fonts.toml instead.

/// How wide each character of a task's name is in the run graph, in em.
pub const TASK_NAME_ADVANCE: f64 = {advance / mono["head"].unitsPerEm:.3f};

/// How wide each character from ' ' to '~' is in a group's title in the run graph, in px.
#[rustfmt::skip]
pub const GROUP_LABEL_WIDTHS: [f64; {len(widths)}] = [
{rows}
];
"""


def main() -> None:
    shutil.rmtree(BRAND / "fonts", ignore_errors=True)
    (BRAND / "fonts").mkdir()
    for_guide(cut("hero", FONTS["hero"]["axes"]), "Hero", 700)
    for_guide(cut("mono", FONTS["mono"]["axes"]), "Mono", 400)
    for family, optical_size, width, weights in GUIDE:
        for weight in weights:
            axes = {"opsz": optical_size, "wdth": width, "wght": weight}
            for_guide(cut("text", axes), family, weight)

    names, faces, files = {}, {}, {}
    for role in FONTS:
        names[role], faces[role], held = for_browsers(role)
        files[names[role]] = held
    put(REPO / "frontend" / "assets", files)
    put(REPO / "site" / "assets" / "fonts", files)
    ui, ui_url = REPO / "frontend", "/assets"
    fill(ui / "style.css", "fonts", css(faces, ui_url))
    fill(ui / "index.html", "preloads", preloads(names, UI_PRELOAD, ui_url))
    site, site_url = REPO / "site" / "index.html", "/assets/fonts"
    fill(site, "preloads", preloads(names, SITE_PRELOAD, site_url))
    fill(site, "fonts", css(faces, site_url))
    (ui / "src" / "font.rs").write_text(graph_widths())


main()
