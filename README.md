# Muvuel

A fast, local-first JSON workbench for inspecting and formatting large payloads, with keyboard navigation and session restore. Muvuel (*moo-VWEL*) blends *mudar* (“to change”) and *vuelta* (“a turn”). This first slice uses Tauri, a portable Rust parser core, Svelte, CodeMirror, and SQLite. Payloads stay on the current device.

## Run locally

Install Node.js 22.20 or newer, Rust 1.94 or newer, and the [Tauri build prerequisites](https://v2.tauri.app/start/prerequisites/) for your platform. On macOS, use the Xcode command-line tools. The first dependency installation needs registry access.

```sh
npm ci
npm run desktop -- dev
```

Paste into the focused editor, open or drop a UTF-8 file, or use **Try an example**. Use **Open documents** to switch tabs and the two icons in the document toolbar to show or hide **Source** and **Structure**. Select a tree row to see its JSON Pointer. **Show in source** reveals the exact value in the editor. Command or Control with O opens a file, T starts a new tab, and S exports the draft.

Choose **System**, **Light**, or **Dark** under **Appearance** or through the command palette. Muvuel remembers the selection on this device.

Use **Format JSON** to indent a draft with two spaces and undo it like any edit. For a read-only file, use **Save formatted copy**. Formatting preserves key order, duplicate keys, number spellings, and string escapes.

Open **Commands** with `⌘⇧P` on macOS or `Ctrl+Shift+P` on Windows and Linux. Search by action name or alias, then use the arrow keys and Enter to run it. Try `pretty`, `copy path`, or `switch tab`.

## Preview limits

- Edit up to 1 MiB of UTF-8 source with up to 10,000 values in the editable tree. Open files up to 100 MiB. Pasted or dropped payloads up to 16 MiB can open in their own read-only tab.
- Read-only tabs page through source and structure. Very dense documents may reach the structure limit while source remains browsable. Reopening a file restores its branch and source position if the original file is still available and unchanged.
- Up to 12 tabs. Drafts, read-only pastes and drops, and view settings are stored in the current user’s app data, including malformed drafts. Treat the local workspace as you would any other unencrypted file containing a payload.

## Verify a change

```sh
npm run verify
```

The check covers the frontend bundle and types, tree navigation and pointer behavior, Rust formatting and lints, parser fidelity, and SQLite recovery. CI also compiles the core for `wasm32-unknown-unknown`.

## Measure desktop navigation

Run the benchmark against either fixture and leave its window in the foreground until the terminal prints `NAVIGATION_BENCHMARK`. It starts a separate development window with a fresh workspace. [20,000-record USGS fixture](https://earthquake.usgs.gov/fdsnws/event/1/query?format=geojson&starttime=2025-01-01&endtime=2026-01-01&eventtype=earthquake&orderby=time-asc&limit=20000), [100 MiB long-string fixture](https://samplefile.com/samples/document/json/).

```sh
npm run bench:navigation -- /path/to/usgs-earthquakes-20000.json
# Or test the 100 MiB long-string fixture.
npm run bench:navigation -- /path/to/json-sample-100mb.json
```

It reports initial open time and p50 and p95 in milliseconds from a scripted interaction to the WebKit frame after the expected UI state appears. Each action has 20 measured trials after warmup. Both fixtures exercise branch navigation, opening and closing the Source pane, source jumps, tab switches, and a source jump during a second import. The palette is measured at idle and during import. The large array also exercises structure scrolling and paging. The large string exercises source scrolling and paging. Compare the results with the provisional 50 ms p95 navigation target. Packaged release builds and physical display latency need their own measurements.

Code is available under either [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE).
