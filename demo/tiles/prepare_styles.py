#!/usr/bin/env python3
"""Point the OpenMapTiles Positron and Dark Matter styles at this demo's Martin.

Reads the upstream style.json files and writes styles/light.json and styles/dark.json
with the basemap, glyphs and sprite on Martin's own endpoints.
Martin turns the relative URLs into absolute ones when it serves a style.

    python3 prepare_styles.py positron.json dark-matter.json
"""

import json
import sys
from pathlib import Path

DROP_LAYERS = {"highway_name_motorway"}

FONTS = {
    "Italic": ["Noto Sans Italic"],
    "Bold": ["Noto Sans Bold"],
}


def font_for(stack: list[str]) -> list[str]:
    for key, font in FONTS.items():
        if any(key in name for name in stack):
            return font
    return ["Noto Sans Regular"]


# Place names sit on top of the coloured zones, so they need more contrast than the original styles give.
PLACE_TEXT = {
    "light": {"text-color": "#2e2b45", "text-halo-color": "#ffffff"},
    "dark": {"text-color": "#f0eefc", "text-halo-color": "#0f0d1c"},
}


def rewrite(style: dict, name: str) -> dict:
    style["name"] = f"Martin demo {name}"
    style["sources"] = {
        "openmaptiles": {
            "type": "vector",
            "url": "/basemap",
            "attribution": '<a href="https://openmaptiles.org/">© OpenMapTiles</a> '
            '<a href="https://www.openstreetmap.org/copyright">© OpenStreetMap contributors</a>',
        }
    }
    style["glyphs"] = "/font/{fontstack}/{range}"
    style["sprite"] = "/sprite/basemap"
    style.pop("metadata", None)
    # Road numbers would crowd the taxi zones drawn on top of the basemap.
    style["layers"] = [layer for layer in style["layers"] if layer["id"] not in DROP_LAYERS]
    for layer in style["layers"]:
        layout = layer.get("layout", {})
        if "text-font" in layout:
            layout["text-font"] = font_for(layout["text-font"])
        # One name per label: the Latin name and the non-Latin one are often the same.
        if "name:nonlatin" in json.dumps(layout.get("text-field", "")):
            layout["text-field"] = ["coalesce", ["get", "name:latin"], ["get", "name"]]
        paint = layer.get("paint", {})
        # The demo's sprite has no wood pattern; a plain fill shows the woods without it.
        paint.pop("fill-pattern", None)
        if "text-halo-width" in paint:
            # A crisp halo keeps labels legible over the coloured taxi zones.
            paint["text-halo-blur"] = 0
            paint["text-halo-width"] = 1.4
        if layer["id"].startswith("place_"):
            paint.update(PLACE_TEXT[name])
        if layer["id"] in ("place_village", "place_town", "place_city"):
            layer["minzoom"] = max(layer.get("minzoom", 0), 11.5)
        if layer["id"] == "water_name":
            # `demo::basemap` puts water names on points (docs/snippets/openmaptiles.yaml), not lines.
            layer["filter"] = ["==", ["geometry-type"], "Point"]
            for key in ("symbol-placement", "symbol-spacing", "text-rotation-alignment"):
                layout.pop(key, None)
        if layer["id"] in ("place_city", "place_city_large"):
            # Regular weight with a halo looks hollow on 1x screens; city names are few, bold reads well.
            layout["text-font"] = ["Noto Sans Bold"]
    return style


def main() -> None:
    out = Path(__file__).parent / "styles"
    out.mkdir(exist_ok=True)
    for src, name in zip(sys.argv[1:3], ("light", "dark"), strict=True):
        style = rewrite(json.loads(Path(src).read_text()), name)
        (out / f"{name}.json").write_text(json.dumps(style, indent=2) + "\n")


if __name__ == "__main__":
    main()
