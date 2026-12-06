# Bundled basemap

`world.pmtiles` is the worldwide zoom 0–4 extract of the Protomaps basemap dated 2026-12-06, version 4.15.2. It includes boundaries and place labels, with Natural Earth land and water data in its low-zoom layers. The app displays OpenStreetMap contributor attribution on the map. [Protomaps layers](https://docs.protomaps.com/basemaps/layers)

© OpenStreetMap contributors. Protomaps distributes the tiles as a Produced Work of OpenStreetMap data under the Open Database License. [OpenStreetMap copyright](https://www.openstreetmap.org/copyright) · [Open Database License 1.0](https://opendatacommons.org/licenses/odbl/1-0/) · [Protomaps downloads](https://docs.protomaps.com/basemaps/downloads)

```sh
pmtiles extract https://build.protomaps.com/20261206.pmtiles world.pmtiles --maxzoom=4
```

SHA-256 `6f0e208b87f368aa19e4acc9a3741546b2fdd65bc4c83b74c2ca591613a3f0a0`.
