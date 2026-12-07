# Muvuel

A local-first workbench for editing and inspecting JSON and XML, browsing large files, and exploring tabular data. Muvuel (*moo-VWEL*) blends *mudar* (“to change”) and *vuelta* (“a turn”). Built with Rust, Tauri, and Svelte.

![Muvuel showing a delivery event in the Source and Structure panes, with the selected value’s path below the tree.](docs/muvuel-screenshot.png)

## Features

- **Source and Structure** — Edit JSON or XML in a resizable split view. Follow breadcrumbs, fold multiline JSON, copy JSON Pointers or namespace-aware XML paths, and jump between tree values and source. Large JSON can build a temporary disk-backed Structure index.
- **Formatting** — Format JSON while preserving key order, duplicate keys, and number spellings. Preview formatted XML.
- **Find** — Search keys, XML names, values, or raw source with text or regex using `⌘F` or `Ctrl+F`. Read matching lines in context and jump to the document or the surrounding record.
- **Records** — Browse JSON arrays and repeated XML elements as tables. Filter, sort, choose nested columns, and save views. Export matching JSON records as JSON, CSV, or XLSX.
- **CSV and Excel import** — Browse delimited text and Excel worksheets as read-only Records tables backed by local JSON snapshots. CSV import detects commas, semicolons, and tabs, uses the first row as headers, and preserves cells as text. XLSX import uses the first populated row as headers, opens the first sheet with data rows, and lists the other sheets in Structure. It shows saved formula results when available.
- **HTTP archives** — Open a `.har` capture to browse requests by method, URL, status, and timing. Select a row to jump to its original JSON.
- **Map** — Plot GeoJSON points, lines, and areas on a street map with roads, railways, and place labels. Map also appears for coordinate-like arrays, where you choose the axes and a coordinate system before plotting. Select any plotted feature to jump to its source.
- **Workspace** — Resume regular tabs across launches. Use the command palette (`⌘⇧P` or `Ctrl+Shift+P`) for keyboard navigation and system, light, or dark appearance.
- **Private tabs** — Choose **New Private Tab** in Commands or press `⌘⇧T` or `Ctrl+Shift+T`. Files opened or dropped from a private tab join the private session. Private tabs and their Find, Records, and Map settings stay in memory. Explicit exports write to the location you choose.

## Records table preview

![Muvuel’s Records table showing shipped orders filtered by status and sorted by total in descending order.](docs/muvuel-records.png)

## Coordinate maps

![Muvuel plotting a GeoJSON line and four points in Zürich on Positron, with streets, railways, buildings, and OpenStreetMap attribution.](docs/muvuel-map.png)

Open **Map** when the root or selected value is GeoJSON, or when the selected array contains coordinate-like rows. For ordinary arrays, use **Map Coordinates** to confirm the field names or tuple positions. The picker includes 268 coordinate systems searchable by name or EPSG code, including Swiss LV95 (EPSG:2056), LV03 (EPSG:21781), WGS 84, Web Mercator, and all WGS 84 UTM zones. Conversions run locally and use grid-free datum transformations for display. [swisstopo coordinate transformations](https://www.swisstopo.admin.ch/en/transformations-3d-position)

Regular tabs use OpenFreeMap’s Positron basemap with a north-up Web Mercator view. The tile provider receives requests for the visible area. Your payload and plotted geometry stay local. The bundled Protomaps overview appears automatically when street tiles are unavailable. Private tabs always use local maps. [OpenFreeMap](https://openfreemap.org/quick_start/)

For offline street and building detail, choose **Open local basemap** and select a regional Protomaps `.pmtiles` archive. **Fit basemap coverage** takes you to the area covered by that file. The archive remains available in its tab until the app exits. [Protomaps downloads and OpenStreetMap licensing](https://docs.protomaps.com/basemaps/downloads)

For example, use the PMTiles CLI to extract Zürich from a pinned Protomaps build.

```sh
pmtiles extract https://build.protomaps.com/20261206.pmtiles zurich.pmtiles --bbox=8.50,47.34,8.60,47.41
```

## Downloads

Download packages, including beta releases, from [GitHub Releases](https://github.com/robinbuerkli/muvuel/releases). For nightly and manual builds, download and extract the artifact for your platform from a successful [Desktop builds](https://github.com/robinbuerkli/muvuel/actions/workflows/desktop-builds.yml) run.

| Platform | Package |
| --- | --- |
| macOS (Apple Silicon and Intel) | Universal `.dmg` |
| Windows x64 | NSIS installer (`*-setup.exe`) or portable `muvuel-windows-x64-portable.exe` |
| Linux x64 | `.AppImage` |

On Windows, run the portable `.exe` directly. It requires the Microsoft Edge WebView2 Runtime, which comes with Windows 11. Muvuel still saves workspace data in your Windows user profile. [Tauri’s WebView2 documentation](https://v2.tauri.app/reference/webview-versions/#webview2-windows)

The macOS packages use ad-hoc signing, so Gatekeeper can show a first-launch warning. On managed Macs, use your IT team’s approved installation route. [Apple’s instructions](https://support.apple.com/en-us/102445)

## Limits

| Feature | Current limits |
| --- | --- |
| Editing | Up to **1 MiB** per draft. Larger files open read-only. |
| Pasting | Up to **16 MiB**. Pastes over 1 MiB open in a separate read-only tab. |
| Opening files | The former **100 MiB** file cap has been removed. **Open File** and native file drops use the same limits. |
| CSV import | UTF-8 files up to **16 MiB**, with a **32 MiB** limit on the resulting JSON snapshot. |
| XLSX import | Workbooks up to **16 MiB**, with a **64 MiB** expanded archive limit and a **32 MiB** JSON snapshot limit. |
| Workspace | Up to **12** open tabs. |
| Read-only Structure | Read-only documents share a **256 MiB** budget for in-memory text and indexes. JSON that exceeds the budget builds a temporary disk index using about 48 bytes per value, up to 4,294,967,295 values if disk space allows. Source remains available while indexing. Large XML that exceeds the budget stays in text mode. |
| Find | Up to **4,096** matches per batch. **Find more** continues a literal search when another batch is available. Regex search has a separate work limit and can return partial results. |
| Map | Displays up to **800 features** and **24,000 vertices** from up to **25,000 rows**, subject to a structural work limit. Partial results are labeled. |
| Records | Up to **300,000** matching rows. Filters can find matches beyond the first 300,000 input records. Copy is capped at **1 MiB**. Export is available for complete results. |

With **Text only**, you can scroll, jump to a byte, and search for literal text. **Disk-backed Structure** also provides the tree, breadcrumbs, and jumps from a value to its original source. Records, structured Find, syntax coloring, and formatted preview require the in-memory index. The temporary JSON index uses approximately 48 bytes per value and is released when the tab closes.

## Development

Install Node.js 22.20+, Rust 1.94+, and the [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/) for your platform.

```sh
npm ci
npm run desktop -- dev
npm run verify
```

Run `npm run test:desktop` to check desktop interactions and session recovery.

On macOS, run the same checks against a bundled webview with an isolated test identifier.

```sh
MUVUEL_PACKAGE_TESTS=1 npm run desktop -- build --ci --debug --bundles app --config '{"identifier":"org.muvuel.smoke"}' -- --locked
npm run test:desktop -- "$PWD/target/debug/bundle/macos/Muvuel.app/Contents/MacOS/muvuel"
```

Run the navigation benchmark with `npm run bench:navigation -- /path/to/fixture.json`. Keep the benchmark window in the foreground until it prints `NAVIGATION_BENCHMARK`. [20,000-record USGS fixture](https://earthquake.usgs.gov/fdsnws/event/1/query?format=geojson&starttime=2025-01-01&endtime=2026-01-01&eventtype=earthquake&orderby=time-asc&limit=20000) · [100 MiB fixture](https://samplefile.com/samples/document/json/)

Run the packaged Map smoke test and benchmarks against the embedded desktop build.

```sh
MUVUEL_PACKAGE_TESTS=1 npm run build
cargo build --features tauri/custom-protocol --locked
node ui/tests/run-desktop-map.mjs target/debug/muvuel
node ui/tests/generate-map-fixture.mjs /tmp/dense-map.geojson
node ui/tests/run-desktop-map.mjs target/debug/muvuel /path/to/usgs.geojson /tmp/dense-map.geojson
```

Set `MUVUEL_MAP_TEST_ARCHIVE` to a local Protomaps file for the test build to include the street basemap smoke check.
Set `MUVUEL_TEST_ONLINE_MAP=1` when running `run-desktop-map.mjs` to also smoke-test Positron against the live provider.

For Search and Records, generate both 100 MiB fixtures with `node ui/tests/analysis-fixtures.mjs /path/to/fixtures` and run the benchmark for each with `MUVUEL_BENCH_ANALYSIS=1`.

Run the disk-backed backend benchmark with `cargo run --release -p muvuel-core --example disk_structure_benchmark --locked`. It streams a synthetic JSON array with 50,000,001 entries and verifies the final Structure page. Allow at least 2.5 GB of temporary space. To measure a real file, append `-- /path/to/fixture.json`.

### Large-file benchmarks

Muvuel backend times on Apple Silicon. The 3 GB Structure timings come from a single run on a 2.8 GB synthetic JSON array with 50,000,001 entries. The 3 GB Find timing is the median for the Texas GeoJSON and includes streaming ZIP decompression. The other rows report medians.

| File size | Build index and read first Structure page | Read final Structure page | Full-file literal Find with no match |
| --- | ---: | ---: | ---: |
| 10 MB | 16.8 ms | 0.027 ms | — |
| 100 MB | 186 ms | 0.069 ms | — |
| 1 GB | 2.29 s | 0.091 ms | — |
| 3 GB | 4.66 s (index build only) | 0.039 ms | 1.91 s |

## Releases

Desktop builds run nightly and can also be dispatched from Actions. To cut a stable release, update `version` in `src-tauri/tauri.conf.json` and push the matching `v` tag, such as `v0.1.0`. Review the draft and its `SHA256SUMS` before publishing. A matching beta tag such as `v0.1.0-beta.1` publishes a prerelease once all packages and checksums are ready.

## License

[MIT](LICENSE)
