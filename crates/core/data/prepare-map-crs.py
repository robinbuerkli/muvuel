"""Generate the map CRS catalogue with projinfo from PROJ 9.9.0 (EPSG v13.102)."""
import json
import subprocess
from pathlib import Path

groups = [
    ("Switzerland", [2056, 21781]),
    ("Geographic", [4258, 4269, 4267, 7844, 4283, 4612, 6668, 4490, 4674, 4167]),
    ("Europe", [27700, 2157, 2154, 3035, 28992, 31370, 3812, 3006, 3067, 2180, 5514, 3763, 2100]),
    ("North America", [3005, 3347, 3978, 5070, 2163, 3338, 3310, 2227, 2263, 2272, 2277, 3435]),
    ("Latin America", [6372, 5367, 9377, 3116, *range(5343, 5350), *range(31972, 31986)]),
    ("Africa", [22992, 26191, 26192, 20137, 20138, 20934, 20935, 20936, 21095, 21096]),
    ("Asia and Oceania", [2039, 7755, 2193, 27200, 3112, 3577, *range(7846, 7860), 6677, 5179, 2326, 3414, 3826]),
    ("Polar", [3413, 3031, 32661, 32761]),
    ("WGS 84 UTM north", range(32601, 32661)),
    ("WGS 84 UTM south", range(32701, 32761)),
    ("ETRS89 UTM", range(25828, 25839)),
    ("NAD83 UTM", range(26901, 26924)),
    ("GDA94 MGA", range(28348, 28359)),
]

# EPSG operations appropriate for approximate offline display with no datum grids.
datum = {
    27700: "+towgs84=446.448,-125.157,542.06,0.15,0.247,0.842,-20.489",
    4267: "+ellps=clrk66 +towgs84=-8,160,176",
}
systems = []
for group, codes in groups:
    for code in codes:
        # PROJ supplies both the axis units and the portable projection parameters.
        def query(fmt):
            return subprocess.check_output(
                ["projinfo", f"EPSG:{code}", "-q", "-o", fmt], text=True
            ).strip()

        obj = json.loads(query("PROJJSON"))
        definition = " ".join(token for token in query("PROJ").split()
                              if token not in {"+type=crs", "+no_defs"} and
                              not (code in datum and token.startswith("+datum=")))
        if code in datum:
            definition += " " + datum[code]
        unit = obj["coordinate_system"]["axis"][0]["unit"]
        if isinstance(unit, dict):
            unit = unit["name"]
        name = {2056: "Swiss LV95 (CH1903+)", 21781: "Swiss LV03 (CH1903)"}.get(code, obj["name"])
        systems.append({"code": code, "group": group, "name": name, "unit": unit,
                        "definition": definition})

Path(__file__).with_name("map-crs.json").write_text(
    "[\n" + ",\n".join("  " + json.dumps(system, ensure_ascii=False) for system in systems) + "\n]\n"
)
