#!/bin/bash
# Puts the fonts fonts.toml names everywhere bettertest draws text: the guide (style_guide.pdf, which this also
# builds), the UI and the homepage. Needs python3 with fonttools and brotli, and typst.
set -e
cd "$(dirname "$0")"
python3 fonts.py
typst compile --font-path fonts --ignore-system-fonts style_guide.typ style_guide.pdf
