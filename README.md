# Muvuel

A local-first workbench for editing and inspecting JSON and XML, browsing large files, and exploring tabular data. Muvuel (*moo-VWEL*) blends *mudar* (“to change”) and *vuelta* (“a turn”). Built with Rust, Tauri, and Svelte.

![Muvuel showing a delivery event in the Source and Structure panes, with the selected value’s path below the tree.](docs/muvuel-screenshot.png)

## Features

- **Source and Structure** — Edit JSON or XML drafts in a resizable split view, browse large files from disk, and jump from a tree selection to its source. Copy values, JSON Pointers, or namespace-aware XML paths.
- **Formatting** — Format JSON while preserving key order, duplicate keys, and number spellings. Preview formatted XML.
- **Find** — Press `⌘F` or `Ctrl+F` to search keys, XML names, values, or raw source with text or regex. Open the results list to see matches in context and jump to their source.
- **Records** — Browse arrays of JSON objects and repeated XML elements as tables. Filter and sort rows, choose columns with nested paths such as `/properties/status`, save views, and export matching JSON records as JSON, CSV, or XLSX.
- **CSV and Excel import** — Browse delimited text and Excel worksheets as read-only Records tables backed by local JSON snapshots. CSV import detects commas, semicolons, and tabs, uses the first row as headers, and preserves cells as text. XLSX import uses the first populated row as headers, opens the first sheet with data rows, and lists the other sheets in Structure. It shows saved formula results when available.
- **HTTP archives** — Open a `.har` capture to browse requests by method, URL, status, and timing. Select a row to jump to its original JSON.
- **Workspace** — Resume regular tabs across launches. Use the command palette (`⌘⇧P` or `Ctrl+Shift+P`) for keyboard navigation and system, light, or dark appearance.
- **Private tabs** — Choose **New Private Tab** in Commands or press `⌘⇧T` or `Ctrl+Shift+T` for a session-only tab. Files opened or dropped from a private tab are also private. Private tabs, their Find and Records state, and commands run from them are excluded from workspace recovery and palette recents. Explicit exports still write to the location you choose.

## Records table preview

![Muvuel’s Records table showing shipped orders filtered by status and sorted by total in descending order.](docs/muvuel-records.png)

## Downloads

Download installers, including beta releases, from [GitHub Releases](https://github.com/robinbuerkli/muvuel/releases). For nightly and manual builds, download and extract the artifact for your platform from a successful [Desktop builds](https://github.com/robinbuerkli/muvuel/actions/workflows/desktop-builds.yml) run.

| Platform | Package |
| --- | --- |
| macOS (Apple Silicon and Intel) | Universal `.dmg` |
| Windows x64 | NSIS `.exe` |
| Linux x64 | `.AppImage` |

The macOS packages use ad-hoc signing, so Gatekeeper can show a first-launch warning. On managed Macs, use your IT team’s approved installation route. [Apple’s instructions](https://support.apple.com/en-us/102445)

## Limits

| Feature | Current limits |
| --- | --- |
| Editing | Up to **1 MiB** per draft. Larger files open read-only. |
| Pasting | Up to **16 MiB**. Pastes over 1 MiB open in a separate read-only tab. |
| Opening files | The former **100 MiB** file cap has been removed. **Open File** and native file drops use the same limits. |
| Workspace | Up to **12** open tabs. |
| Read-only Structure | Open read-only documents share a **256 MiB** memory budget for buffered text, indexes, and formatting checkpoints. A file over **128 MiB** opens as text. Smaller files can also open without an index when the workspace is already using memory or the JSON has many values. |
| Find | Up to **4,096** matches per batch. **Find more** continues a literal search when another batch is available. Regex search has a separate work limit and can return partial results. |
| Records | Up to **300,000** matching rows. Filters can find matches beyond the first 300,000 input records. Copy is capped at **1 MiB**. Export is available for complete results. |

With **Text only**, you can scroll, jump to a byte, and search for literal text. Structure, Records, syntax coloring, and formatted preview require an index.

## Development

Install Node.js 22.20+, Rust 1.94+, and the [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/) for your platform.

```sh
npm ci
npm run desktop -- dev
npm run verify
```

Run `npm run test:desktop` to check desktop interactions and session recovery.

Run the navigation benchmark with `npm run bench:navigation -- /path/to/fixture.json`. Keep the benchmark window in the foreground until it prints `NAVIGATION_BENCHMARK`. [20,000-record USGS fixture](https://earthquake.usgs.gov/fdsnws/event/1/query?format=geojson&starttime=2025-01-01&endtime=2026-01-01&eventtype=earthquake&orderby=time-asc&limit=20000) · [100 MiB fixture](https://samplefile.com/samples/document/json/)

For Search and Records, generate both 100 MiB fixtures with `node ui/tests/analysis-fixtures.mjs /path/to/fixtures` and run the benchmark for each with `MUVUEL_BENCH_ANALYSIS=1`.

### Large-file benchmarks

Muvuel backend times on Apple Silicon. The 3 GB Structure timings come from a single run on a 2.8 GB synthetic JSON array with 50,000,001 entries. The 3 GB Find timing is the median for the Texas GeoJSON and includes streaming ZIP decompression. The other rows report medians.

| File size | Build index and read first Structure page | Read final Structure page | Full-file literal Find with no match |
| --- | ---: | ---: | ---: |
| 10 MB | 16.8 ms | 0.027 ms | — |
| 100 MB | 186 ms | 0.069 ms | — |
| 1 GB | 2.29 s | 0.091 ms | — |
| 3 GB | 4.66 s (index build only) | 0.039 ms | 1.91 s |

## Releases

Desktop builds run nightly and can also be dispatched from Actions. To cut a stable release, update `version` in `src-tauri/tauri.conf.json` and push the matching `v` tag, such as `v0.1.0`. Review the draft and its `SHA256SUMS` before publishing. A matching beta tag such as `v0.1.0-beta.1` publishes a prerelease once all three installers and the checksums are built.

## License

[MIT](LICENSE)
