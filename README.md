# Muvuel

A fast, local-first JSON workbench for inspecting and formatting large payloads, with keyboard navigation and session restore. Muvuel (*moo-VWEL*) blends *mudar* (“to change”) and *vuelta* (“a turn”). Built with Rust, Tauri, and Svelte.

![Muvuel showing example JSON beside its expandable structure tree, with the selected value’s JSON Pointer below.](docs/muvuel-screenshot.png)

- Edit JSON drafts up to 1 MiB. Larger files open read-only. If the available index budget is too small, browse directly from disk and use literal Find or jump to a byte. Paste is limited to 16 MiB.
- Jump from a tree value to its source, copy its JSON Pointer, or format JSON while preserving key order, duplicate keys, and number spellings.
- Find keys, values, or raw source with `⌘F` or `Ctrl+F`. Open an array of objects as a records table to filter, sort, and export its rows. Use field paths like `/properties/status` for nested columns.
- Resume your local workspace across launches. Open Commands with `⌘⇧P` or `Ctrl+Shift+P` to navigate and switch between system, light, and dark appearance.

## Records table preview

![Muvuel’s Records table showing five shipped orders filtered by status and sorted by total.](docs/muvuel-records.png)

## Downloads

Get tagged builds from [GitHub Releases](https://github.com/robinbuerkli/muvuel/releases). Nightly and manual builds are available from the successful [Desktop builds](https://github.com/robinbuerkli/muvuel/actions/workflows/desktop-builds.yml) runs. Download the artifact for your platform and extract the installer.

| Platform | Package |
| --- | --- |
| macOS (Apple Silicon and Intel) | Universal `.dmg` |
| Windows x64 | NSIS `.exe` |
| Linux x64 | `.AppImage` |

The macOS packages use ad-hoc signing, so Gatekeeper can show a first-launch warning. On managed Macs, use your IT team’s approved installation route. [Apple’s instructions](https://support.apple.com/en-us/102445)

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

Proposals for filtering, mapping, and other features live in [OpenSpec](openspec/changes/).

## Releases

Desktop builds run nightly and can also be dispatched from Actions. To cut a stable release, update `version` in `src-tauri/tauri.conf.json` and push the matching `v` tag, such as `v0.1.0`. Review the draft and its `SHA256SUMS` before publishing. A matching beta tag such as `v0.1.0-beta.1` publishes a prerelease once all three installers and the checksums are built.

## License

[MIT](LICENSE)
