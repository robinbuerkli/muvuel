import { invoke } from '@tauri-apps/api/core';
import { emit } from '@tauri-apps/api/event';
import { EditorView } from '@codemirror/view';
import { foldedRanges } from '@codemirror/language';
import { undo } from '@codemirror/commands';
import workbookUrl from './fixtures/places.xlsx?url&inline';

const trials = 20;
const warmups = 3;
const frame = () => new Promise((resolve) => requestAnimationFrame(resolve));
const delay = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
const find = (selector) => document.querySelector(selector);
const open = () => find('button[aria-label="Open file"]');
const tree = () => find('section[aria-label="Read-only structure"] .tree-scroll');
const marker = () => find('section[aria-label="Read-only Source"] mark');
const source = () => find('section[aria-label="Read-only Source"] .large-source');
const tabs = () => [...document.querySelectorAll('.document-tab')];
const branch = () => find('nav[aria-label="Current branch"] .branch-name')?.textContent.trim();
const inBranch = (name) => branch() === name && tree()?.getAttribute('aria-busy') === 'false';
const viewPicker = () => find('select[aria-label="Document view"]');
const toggleSourcePane = () => setField(viewPicker(), viewPicker().value === 'tree' ? 'split' : 'tree');
const paletteInput = () => find('dialog[open] input[role="combobox"]');
const findResults = () => find('[role="listbox"][aria-label="Find results"]');
const resultToggle = () => find('.find-bar button[aria-controls="find-results"]')
  ?? [...document.querySelectorAll('.find-bar button')].find(button => button.textContent === 'Results');
const sidebarToggle = () => find('button[aria-controls="document-sidebar"]');
const splitHandle = () => find('.pane-divider');
const activeCrumb = () => find('[aria-label="Structure path"] [aria-current="location"]')?.textContent;
const recordsControl = (name) => find(`.records-head [data-panel="${name}"]`);
const filterChip = () => find('.records-head button[aria-label^="Edit filter "]');
const privateMarker = 'muvuel-private-smoke';
const mac = /Mac/.test(navigator.platform);

function key(target, key, modifiers = {}) {
  target.dispatchEvent(new KeyboardEvent('keydown', { key, bubbles: true, cancelable: true, ...modifiers }));
}

async function until(predicate, description, animation = false) {
  const deadline = performance.now() + 15_000;
  while (performance.now() < deadline) {
    if (!animation && (mode.has('smoke') || mode.has('restore'))) await delay(16);
    else await frame();
    if (predicate()) return;
  }
  throw new Error(`Timed out waiting for ${description}`);
}

async function recordsOptions(name) {
  recordsControl(name).click();
  await until(() => find('#records-options'), `${name} options`);
  return find('#records-options');
}

async function measure(action, complete, description) {
  const start = performance.now();
  action();
  await until(complete, description, true);
  // A later frame gives WebKit a rendering opportunity after the requested state exists.
  await frame();
  return performance.now() - start;
}

async function sample(name, action) {
  const times = [];
  for (let index = 0; index < trials + warmups; index++) {
    await delay(index % 16);
    const elapsed = await action(index);
    if (index >= warmups) times.push(elapsed);
  }
  return summarize(name, times);
}

function summarize(name, times) {
  times.sort((a, b) => a - b);
  const percentile = (fraction) => Number(times[Math.ceil(fraction * times.length) - 1].toFixed(1));
  return { action: name, trials: times.length, p50Ms: percentile(0.50), p95Ms: percentile(0.95) };
}

async function paletteTrial() {
  const opened = await measure(() => key(document.activeElement, 'p', { shiftKey: true, metaKey: mac, ctrlKey: !mac }),
    () => paletteInput() && document.activeElement === paletteInput(), 'focused command palette');
  const filtered = await measure(() => {
    paletteInput().value = 'focus structure';
    paletteInput().dispatchEvent(new Event('input', { bubbles: true }));
  }, () => find('#command-focus-tree[aria-selected="true"]') && !find('#command-new-tab'), 'command results');
  const navigated = await measure(() => key(paletteInput(), 'Enter'),
    () => !paletteInput() && document.activeElement === tree(), 'focused Structure pane');
  return [opened, filtered, navigated];
}

function paletteResults(measurements, suffix = '') {
  const names = ['Open command palette', 'Filter commands', 'Focus pane through palette'];
  return names.map((name, index) => summarize(name + suffix, measurements.map((trial) => trial[index])));
}

async function benchmark() {
  await until(() => open() && !open().disabled, 'the workbench');
  if (tabs().length !== 1 || !tabs()[0].textContent.includes('Untitled')) {
    throw new Error('Use a fresh benchmark workspace.');
  }
  const initial = tabs()[0].querySelector('.tab-label');
  const firstOpenMs = await measure(() => open().click(), () => inBranch('root'), 'the indexed fixture');
  const fixture = tabs()[1].querySelector('.tab-label');
  fixture.closest('.document-tab').scrollIntoView({ block: 'nearest' });
  const wide = Boolean(find('button[aria-label="Open children of features"]'));
  const preview = find('button[aria-label="Formatted preview"]');
  preview.click();
  await until(() => preview.getAttribute('aria-pressed') === 'true' && source()?.textContent.includes('{\n  "'), 'the formatted preview');
  source().scrollTop = source().scrollHeight;
  await until(() => source().querySelectorAll('.chunk-start').length >= 2, 'the next formatted chunk after scrolling');
  if (source().querySelectorAll('.chunk-start').length > 5) throw new Error('Too many JSON chunks were rendered.');
  preview.click();
  await until(() => preview.getAttribute('aria-pressed') === 'false' && source(), 'return to original JSON');
  toggleSourcePane();
  await until(() => !source(), 'structure only');
  if (wide) {
    const type = find('.row-reveal[title="Show type in Source"]');
    const { right, top, height } = type.closest('.large-row').getBoundingClientRect();
    if (document.elementFromPoint(right - 4, top + height / 2)?.closest('button') !== type) {
      throw new Error('The row action did not cover the space beside the value.');
    }
    type.click();
    await until(() => marker()?.querySelector('.json-key')?.textContent === '"type"' &&
      marker()?.querySelector('.json-string')?.textContent === '"FeatureCollection"', 'the highlighted GeoJSON entry');
    if (getComputedStyle(marker().querySelector('.json-key')).color === getComputedStyle(marker().querySelector('.json-string')).color ||
        type.closest('.large-row').getAttribute('aria-current') !== 'true') throw new Error('Show in Source did not link the row to its colored entry.');
    toggleSourcePane();
    await until(() => !source(), 'structure only');
  }
  const container = wide ? 'features' : 'records';
  const array = find(`button[aria-label="Open children of ${container}"]`);
  if (!array) throw new Error('Choose the USGS fixture or the 100 MiB records fixture.');
  const records = find(`button[aria-label="Open records table for ${container}"]`);
  for (const control of [array, records]) {
    const { x, y, width, height } = control.getBoundingClientRect();
    if (document.elementFromPoint(x + width / 2, y + height / 2)?.closest('button') !== control) {
      throw new Error('The row action obscured a Structure control.');
    }
  }
  array.click();
  await until(() => inBranch(container), 'the records array');
  if (source()) throw new Error('Opening a branch unexpectedly revealed JSON.');

  const results = [];
  function scroll(viewport, index) {
    const target = index % 2 ? 0 : 384;
    return measure(() => { viewport.scrollTop = target; }, () => viewport.scrollTop === target, 'the scroll position');
  }
  if (wide) {
    results.push(await sample('Scroll within 200 rows', (index) => scroll(tree(), index)));
    await measure(() => { tree().scrollTop = 0; }, () => find('.large-row button[aria-label="Open children of 0"]'), 'the first row');
  }

  results.push(await sample('Open record or return to parent', (index) => {
    const back = index % 2 === 1;
    const button = back ? find('nav[aria-label="Current branch"] button') : find('.large-row button[aria-label="Open children of 0"]');
    return measure(() => button.click(), () => inBranch(back ? container : '0'), 'the requested branch');
  }));
  if (wide) {
    if (!inBranch(container)) {
      find('nav[aria-label="Current branch"] button').click();
      await until(() => inBranch(container), 'the parent array');
    }
    results.push(await sample('Scroll across Structure windows', (index) => {
      const row = index % 2 === 1 ? 0 : 200;
      return measure(() => { tree().scrollTop = row * 36; }, () => inBranch(container) &&
        find('.large-row button[aria-label="Open children of ' + row + '"]'), 'the requested record row');
    }));
  }
  const browseBranch = branch();
  toggleSourcePane();
  await until(() => marker(), 'source beside structure');
  results.push(await sample('Toggle source pane beside structure', (index) => {
    const show = index % 2 === 1;
    return measure(toggleSourcePane, () => inBranch(browseBranch) && Boolean(marker()) === show,
      show ? 'both panes' : 'structure only');
  }));
  if (!marker()) {
    toggleSourcePane();
    await until(() => marker(), 'source beside structure');
  }
  if (!wide) {
    results.push(await sample('Scroll within a source page', (index) => scroll(source(), index)));
    const count = () => source().querySelectorAll('.chunk-start').length;
    source().scrollTop = source().scrollHeight;
    await until(() => count() >= 2, 'additional JSON text after scrolling');
  }
  let nextSourceRow = 0;
  async function jump() {
    const previous = marker();
    const rows = tree().querySelectorAll('.row-reveal');
    const row = rows[nextSourceRow];
    nextSourceRow = 1 - nextSourceRow;
    return measure(() => row.click(), () => marker() && marker() !== previous, 'the source highlight');
  }
  results.push(await sample('Jump to available source', jump));
  results.push(await sample('Switch to a loaded tab', async () => {
    initial.click();
    await until(() => find('.cm-editor'), 'the scratch tab');
    return measure(() => fixture.click(), () => inBranch(browseBranch) && marker(), 'the loaded read-only tab');
  }));
  const idlePalette = [];
  for (let index = 0; index < trials + warmups; index++) {
    await delay(index % 16);
    const timings = await paletteTrial();
    if (index >= warmups) idlePalette.push(timings);
  }
  results.push(...paletteResults(idlePalette));

  const importingPalette = [];
  results.push(await sample('Jump to source during another import', async (index) => {
    initial.click();
    await until(() => find('.cm-editor'), 'the scratch tab');
    open().click();
    fixture.click();
    await until(() => inBranch(browseBranch) && marker(), 'the loaded tab during import');
    if (!open().disabled) throw new Error('The secondary import finished before the measured interaction.');
    const elapsed = await jump();
    const timings = await paletteTrial();
    if (index >= warmups) importingPalette.push(timings);
    if (!open().disabled) throw new Error('The secondary import finished before the measured frame.');
    await until(() => {
      const error = find('.notice[role="alert"]');
      if (error) throw new Error(`The secondary import failed: ${error.innerText}`);
      return !open().disabled && tabs().length === 3;
    }, `secondary import ${index + 1}`);
    tabs()[2].querySelector('.close').click();
    return elapsed;
  }));
  results.push(...paletteResults(importingPalette, ' during import'));
  return { fixture: fixture.title, firstOpenMs: Number(firstOpenMs.toFixed(1)), webview: navigator.userAgent, results };
}

function setField(element, value) {
  element.value = value;
  element.dispatchEvent(new Event(element.tagName === 'SELECT' ? 'change' : 'input', { bubbles: true }));
}

async function benchmarkAnalysis() {
  await until(() => open() && !open().disabled, 'the workbench');
  await emit('navigation-benchmark-ready');
  await delay(120);
  open().click();
  await until(() => inBranch('root'), 'read-only document');
  const wide = Boolean(find('button[aria-label="Open records table for records"]'));
  const statusOf = (selector) => find(selector + ' [role="status"]')?.textContent ?? '';
  const findStatus = () => statusOf('.find-bar');
  const recordStatus = () => statusOf('.records-head');
  const recordRows = () => [...document.querySelectorAll('.records-scroll tbody tr[aria-rowindex]')];
  const containingTable = () => find('.structure-pane button[aria-label="Open containing records table"]');
  let nextRow = 0;
  const jump = async (workload) => {
    const previous = marker();
    const row = tree().querySelectorAll('.row-reveal')[nextRow];
    nextRow = 1 - nextRow;
    return measure(() => row.click(), () => marker() && marker() !== previous, 'a source jump during ' + workload);
  };
  const results = [await sample('Idle source jump', () => jump('idle browsing'))];

  key(document.activeElement, 'f', { metaKey: mac, ctrlKey: !mac });
  await until(() => find('.find-bar input') === document.activeElement, 'focused Find');
  const submitFind = (term) => {
    setField(find('.find-bar input'), term);
    find('.find-bar').requestSubmit();
  };
  results.push(await sample('Find rare match and reveal it', async () => {
    const previous = marker();
    const start = performance.now();
    submitFind('muvuel-bench-rare');
    await until(() => findStatus().includes('1 of 1') && marker() !== previous
      && marker()?.textContent === 'muvuel-bench-rare', 'a rare match outside the initial source page');
    return performance.now() - start;
  }));
  if (wide) {
    await until(() => inBranch('99999') && tree().querySelector('[aria-current="true"] .node-label')?.textContent === 'text',
      'highlighted read-only Find result in Structure');
    const preview = find('button[aria-label="Formatted preview"]');
    const rawMarker = marker();
    preview.click();
    await until(() => preview.getAttribute('aria-pressed') === 'true' && marker() !== rawMarker &&
      marker()?.textContent === 'muvuel-bench-rare', 'the original Find span in formatted JSON');
    const formattedMarker = marker();
    preview.click();
    await until(() => preview.getAttribute('aria-pressed') === 'false' && marker() !== formattedMarker &&
      marker()?.textContent === 'muvuel-bench-rare', 'the original Find span after disabling the preview');
    resultToggle().click();
    await until(() => find('#find-hit-0 .hit-path')?.textContent === '/records/99999/text'
      && find('#find-hit-0 mark')?.textContent === 'muvuel-bench-rare', 'context for the distant Find result');
    results.push(await sample('Reveal contextual Find result', () => {
      const previous = marker();
      return measure(() => find('#find-hit-0').click(), () => marker() !== previous
        && marker()?.textContent === 'muvuel-bench-rare', 'source jump from Find results');
    }));
    resultToggle().click();
    containingTable().click();
    await until(() => recordStatus().includes('100,000'), 'the containing table from the read-only match');
    find('[aria-label="Close records table"]').click();
    const revealRare = async () => {
      find('button[aria-label="Next match"]').click();
      await until(() => inBranch('99999') && activeCrumb() === 'text', 'breadcrumb for the distant match');
    };
    results.push(await sample('Navigate to an ancestor from its breadcrumb', async () => {
      await revealRare();
      return measure(() => find('[aria-label="Structure path"] button[aria-label="Go to records"]').click(),
        () => inBranch('records') && activeCrumb() === 'records', 'breadcrumb ancestor with its loaded children');
    }));
    await revealRare();
    for (const name of ['records', 'root']) {
      find('nav[aria-label="Current branch"] button').click();
      await until(() => inBranch(name), 'the parent branch');
    }
  }
  submitFind('muvuel-bench-cancel');
  const cancelFind = () => [...find('.find-bar').querySelectorAll('button')].find(button => button.textContent === 'Cancel');
  await until(() => cancelFind() || findStatus().includes('0 matches'), 'a pending or completed Find job');
  const cancelButton = cancelFind();
  if (cancelButton) {
    cancelButton.click();
    await until(() => findStatus().includes('Search cancelled'), 'cancelled Find');
  }
  const findTimes = [];
  const searchPalette = [];
  results.push(await sample('Source jump while starting Find', async (trial) => {
    const start = performance.now();
    submitFind('muvuel-bench-absent-' + trial);
    const navigation = await jump('Find');
    const timings = wide ? await paletteTrial() : undefined;
    await until(() => findStatus().includes('0 matches'), 'a complete no-match scan');
    if (trial >= warmups) {
      findTimes.push(performance.now() - start);
      if (timings) searchPalette.push(timings);
    }
    return navigation;
  }));
  results.push(summarize('Find no-match completion', findTimes));
  if (wide) results.push(...paletteResults(searchPalette, ' during Find'));
  key(find('.find-bar input'), 'Escape');

  if (wide) {
    find('button[aria-label="Open records table for records"]').click();
    await until(() => recordRows().length > 0 && recordStatus().includes('100,000'), 'the first record page');
    find('.records-scroll').scrollTop = 1_700;
    await until(() => find('button[aria-label="Show record 50"]'), 'the next record window');
    const seek = find('form[aria-label="Record navigation"]');
    setField(seek.querySelector('input'), '90001');
    seek.requestSubmit();
    await until(() => find('button[aria-label="Show record 90000"]'), 'a distant virtual record');
    if (recordRows().length >= 50) throw new Error('The table rendered more rows than its viewport requires.');
    const filtered = [];
    results.push(await sample('Source jump while starting a typed filter', async (trial) => {
      if (filterChip()) {
        filterChip().click();
        await until(() => find('#records-options'), 'active filter editor');
        find('#records-options button[type="button"]').click();
        await until(() => recordStatus().includes('100,000'), 'the unfiltered table');
      }
      const filter = (await recordsOptions('Filters')).querySelector('form');
      setField(filter.querySelector('[aria-label="Filter field"]'), '/status');
      setField(filter.querySelector('select'), 'greaterEqual');
      setField(filter.querySelector('[aria-label="Filter operand"]'), '500');
      const start = performance.now();
      filter.requestSubmit();
      const navigation = await jump('filtering');
      await until(() => recordStatus().includes('50,000'), 'the typed filter result');
      if (trial >= warmups) filtered.push(performance.now() - start);
      return navigation;
    }));
    results.push(summarize('Typed filter first page and final count', filtered));
    const sorted = [];
    const sortPalette = [];
    filterChip().click();
    await until(() => find('#records-options'), 'active filter editor before sorting');
    find('#records-options button[type="button"]').click();
    await until(() => recordStatus().includes('100,000'), 'unfiltered table before sorting');
    results.push(await sample('Source jump while starting a sort', async (trial) => {
      const sort = (await recordsOptions('Sort')).querySelector('form');
      setField(sort.querySelector('input'), '/n');
      const descending = trial % 2 === 0;
      const direction = sort.querySelector('select');
      const option = [...direction.options].find((option) => option.textContent === (descending ? 'Descending' : 'Ascending'));
      setField(direction, option.value);
      const start = performance.now();
      sort.requestSubmit();
      const record = descending ? '99999' : '0';
      const complete = until(() => recordRows()[0]?.querySelector('th button')?.getAttribute('aria-label') === 'Show record ' + record,
        'the sorted records').then(() => performance.now() - start);
      const navigation = await jump('sorting');
      const timings = await paletteTrial();
      const elapsed = await complete;
      if (trial >= warmups) {
        sorted.push(elapsed);
        sortPalette.push(timings);
      }
      return navigation;
    }));
    results.push(summarize('Stable sort first page and final count', sorted));
    results.push(...paletteResults(sortPalette, ' during sort'));
    if (mode.has('packaged')) {
      const exports = [];
      results.push(await sample('Source jump while exporting records', async (trial) => {
        const options = await recordsOptions('Export');
        const button = [...options.querySelectorAll('button')].find(item => item.textContent === 'Export JSON…');
        const start = performance.now();
        button.click();
        const complete = until(() => recordStatus().includes('Exported matching rows'), 'complete export').then(() => performance.now() - start);
        const navigation = await jump('export');
        const elapsed = await complete;
        if (trial >= warmups) exports.push(elapsed);
        return navigation;
      }));
      results.push(summarize('Complete Records export', exports));
    }
    const initial = tabs()[0].querySelector('.tab-label');
    const fixture = tabs()[1].querySelector('.tab-label');
    initial.click();
    await until(() => find('.cm-editor') && !find('.records-panel'), 'independent scratch tab');
    fixture.click();
    await until(() => recordStatus().includes('100,000') && recordRows().length > 0, 'restored table for original tab');
    await until(() => find('.save-status')?.textContent === 'Saved locally', 'the saved workspace');
    const workspace = await invoke('load_session');
    if (JSON.stringify(workspace).includes(privateMarker) || workspace.tabs.some(tab => tab.privateTab)) {
      throw new Error('Private work was present after relaunch.');
    }
    const saved = workspace.tabs.find((tab) => tab.table);
    if (saved?.table.query.sort?.field[0] !== 'n' || saved?.table.query.filters.length !== 0
      || saved.find?.term !== 'muvuel-bench-absent-22') throw new Error('Saved analysis settings did not round trip.');
  }
  const fixture = tabs()[1].querySelector('.tab-label').title;
  const files = new DataTransfer();
  files.items.add(new File(['{\r\n  "events":[{"🚀":"s\\u006eow snow"}]\r\n}'], 'Find example.json'));
  window.dispatchEvent(new DragEvent('drop', { dataTransfer: files }));
  await until(() => document.querySelector('h1')?.textContent === 'Find example.json' && find('.cm-editor'), 'CRLF draft');
  key(document.activeElement, 'f', { metaKey: mac, ctrlKey: !mac });
  await until(() => find('.find-bar input') === document.activeElement, 'draft Find');
  submitFind('snow');
  const selected = () => {
    const view = EditorView.findFromDOM(find('.cm-editor'));
    const { from, to } = view.state.selection.main;
    return view.state.sliceDoc(from, to);
  };
  await until(() => findStatus().includes('1 of 2') && selected() === 's\\u006eow', 'decoded draft Find range');
  await until(() => find('[role="treeitem"][aria-selected="true"] .node-label')?.textContent === '🚀',
    'selected Find result inside a collapsed record');
  key(find('.find-bar input'), 'Enter', { shiftKey: true });
  await until(() => findStatus().includes('2 of 2') && selected() === 'snow', 'wrapped previous draft match');
  const draftTree = find('[role="tree"]');
  draftTree.focus();
  key(draftTree, ' ');
  await until(() => selected() === '"🚀":"s\\u006eow snow"', 'keyboard reveal of the editable entry');
  key(find('.find-bar input'), 'Enter');
  await until(() => selected() === 's\\u006eow', 'next editable Find result');
  find('[role="treeitem"][aria-selected="true"]').click();
  await until(() => selected() === '"🚀":"s\\u006eow snow"', 'selected editable JSON entry including its key');
  if (document.activeElement !== draftTree) throw new Error('Revealing JSON moved focus out of Structure.');
  containingTable().click();
  await until(() => recordStatus().includes('1 row'), 'the containing table from the draft match');
  const divider = find('[role="separator"][aria-label="Resize records table"]');
  const tableHeight = () => find('.records-panel')?.getBoundingClientRect().height;
  const originalHeight = tableHeight();
  key(divider, 'ArrowUp');
  await until(() => tableHeight() > originalHeight, 'keyboard-resized records table');
  const enlargedHeight = tableHeight();
  // Synthetic pointer events do not register an active pointer with the WebView.
  divider.setPointerCapture = () => {};
  divider.dispatchEvent(new PointerEvent('pointerdown', { bubbles: true, pointerId: 1, clientY: 100, button: 0 }));
  divider.dispatchEvent(new PointerEvent('pointermove', { bubbles: true, pointerId: 1, clientY: 124 }));
  divider.dispatchEvent(new PointerEvent('lostpointercapture', { bubbles: true, pointerId: 1 }));
  await until(() => tableHeight() < enlargedHeight, 'drag-resized records table');
  const resizedHeight = tableHeight();
  find('[aria-label="Close records table"]').click();
  await until(() => !find('.records-panel'), 'closed records table');
  containingTable().click();
  await until(() => tableHeight() === resizedHeight, 'remembered records table height');
  await until(() => find('.save-status')?.textContent === 'Saved locally', 'the saved benchmark workspace');
  const workspace = await invoke('load_session');
  const id = workspace.tabs.find(tab => tab.title === fixture).id;
  const bytes = (value) => new TextEncoder().encode(JSON.stringify(value)).length;
  const sampleBridge = async (command, args) => {
    const response = await invoke(command, args);
    return { requestBytes: bytes(args), responseBytes: bytes(response) };
  };
  let job = Date.now() * 1024 + 1024;
  const findArgs = { id, job, document: { format: 'json' }, options: { term: 'muvuel-bench-rare', scope: 'both', caseSensitive: false, regex: false } };
  const bridge = { find: await sampleBridge('find_in_document', findArgs) };
  if (wide) {
    const scope = (await invoke('large_page', { id, scope: 0, offset: 0 })).rows.find(row => row.label === 'records').id;
    const token = ++job;
    bridge.records = await sampleBridge('query_records', { id, job: token, document: { format: 'json' }, query: { scope } });
    bridge.page = await sampleBridge('record_page', { id, token, offset: 50 });
  }
  const inFlight = invoke('find_in_document', { ...findArgs, job: ++job }).catch(() => undefined);
  const cancelStart = performance.now();
  await invoke('cancel_analysis', { job });
  await inFlight;
  const cancellationMs = Number((performance.now() - cancelStart).toFixed(1));
  return { fixture, webview: navigator.userAgent, results, bridge, cancellationMs };
}

async function smoke(restoring) {
  await until(() => open() && !open().disabled, 'the workbench');
  const count = () => find('.records-head [role="status"]')?.textContent ?? '';
  const header = () => find('.document-title h1')?.textContent;
  const viewShortcut = (digit) => key(document.activeElement ?? document.body, digit, { metaKey: mac, ctrlKey: !mac });
  const selectedTreeValue = () => find('[role="treeitem"][aria-selected="true"] .node-value')?.textContent;
  async function runCommand(command, id) {
    find('button[aria-label="Command Palette"]').click();
    await until(paletteInput, 'open command palette');
    setField(paletteInput(), command);
    await until(() => find('#command-' + id + '[aria-selected="true"]'), command);
    key(paletteInput(), 'Enter');
  }
  if (restoring) {
    await until(() => header() === 'records.json' && marker() && count().includes('419'), 'restored document, Source pane, and Records table');
    const workspace = await invoke('load_session');
    const tab = workspace.tabs.find((tab) => tab.id === workspace.activeId);
    if (tab.cursor === 0 || tab.table.query.sort.field[0] !== 'n' || tab.table.query.filters[0].operand !== '200') {
      throw new Error('The saved selection, sort, or filter was lost.');
    }
    if (!tab.navigation?.location?.seen.includes('source') || tab.navigation.scroll.sourceRange[0] !== tab.cursor) {
      throw new Error('The saved shared location and Source range were lost.');
    }
    const views = await recordsOptions('Views');
    if (![...views.querySelectorAll('button')].some(button => button.textContent === 'Status review')) {
      throw new Error('The saved view was lost after relaunch.');
    }
    key(document.activeElement, 'Escape');
    await until(() => !find('#records-options') && document.activeElement === recordsControl('Views'), 'restored view trigger focus');
    await until(() => activeCrumb() === '1' && sidebarToggle().getAttribute('aria-expanded') === 'false' && splitHandle()?.getAttribute('aria-valuenow')
      === splitHandle()?.getAttribute('aria-valuemax'), 'restored sidebar and clamped split');
    const viewport = find('.workbench').getBoundingClientRect();
    const sourceWidth = find('.source-pane').getBoundingClientRect().width;
    const structureWidth = find('.structure-pane').getBoundingClientRect().width;
    if (innerWidth > 740 || viewport.right > innerWidth || Math.min(sourceWidth, structureWidth) < 179
      || JSON.parse(localStorage.getItem('muvuel.layout')).share < 0.8) {
      throw new Error('The saved preferred split did not clamp to the smaller window.');
    }
    sidebarToggle().focus();
    sidebarToggle().click();
    await until(() => sidebarToggle().closest('.brand') && document.activeElement === sidebarToggle()
      && sidebarToggle().getAttribute('aria-label') === 'Collapse sidebar' && tabs().length > 1, 'reopened sidebar with focus on its collapse control');
    tabs().find(tab => tab.querySelector('.tab-label').title === 'invoice.xml')?.querySelector('.tab-label').click();
    await until(() => header() === 'invoice.xml' && find('[aria-label="Set format"]')?.textContent === 'XML'
      && find('[role="treeitem"][aria-selected="true"] .node-label')?.textContent === '@value' && activeCrumb() === '@value',
    'restored XML draft format and attribute selection');
    tabs().find(tab => tab.querySelector('.tab-label').title === 'places.csv').querySelector('.tab-label').click();
    await until(() => header() === 'places.csv' && find('button[title=\'"00123"\']'), 'restored CSV Records').catch(error => {
      throw new Error(error.message + ' ' + JSON.stringify({
        title: header(), view: viewPicker()?.value, records: count(), notice: find('.notice')?.textContent,
        workbench: find('.workbench .empty')?.textContent,
        source: source()?.textContent.slice(0, 80),
        buttons: [...document.querySelectorAll('.records-scroll tbody button')].map(button => button.title),
      }));
    });
    tabs().find(tab => tab.querySelector('.tab-label').title === 'places.XLSX').querySelector('.tab-label').click();
    await until(() => header() === 'places.XLSX' && find('button[title="12.5"]'), 'restored XLSX worksheet');
    tabs().find(tab => tab.querySelector('.tab-label').title === 'capture.har').querySelector('.tab-label').click();
    await until(() => header() === 'capture.har' && find('button[title="Sort by /response/status"]'), 'restored HAR request table');
    return;
  }
  if (sidebarToggle().getAttribute('aria-expanded') === 'false') sidebarToggle().click();
  await until(() => tabs().length === 1, 'expanded document sidebar');
  const workspaceWidth = find('.workspace').getBoundingClientRect().width;
  if (!sidebarToggle().closest('.brand')) throw new Error('Collapse belongs in the sidebar header.');
  sidebarToggle().focus();
  sidebarToggle().click();
  await until(() => !tabs().length && open()?.getBoundingClientRect().width > 0
    && find('.workspace').getBoundingClientRect().width > workspaceWidth && sidebarToggle().closest('.document-title')
    && sidebarToggle().getAttribute('aria-label') === 'Expand sidebar'
    && document.activeElement === sidebarToggle(), 'collapsed sidebar with focus on the header expand control');
  for (const label of ['Open file', 'Command Palette', 'Find in document']) {
    const button = find(`.document-tools button[aria-label="${label}"]`);
    const bounds = button.getBoundingClientRect();
    const icon = button.firstElementChild.getBoundingClientRect();
    if (icon.width !== 16 || icon.height !== 16 || Math.abs(icon.x + 8 - (bounds.x + bounds.width / 2)) > 1
      || Math.abs(icon.y + 8 - (bounds.y + bounds.height / 2)) > 1) {
      throw new Error(`The ${label} icon must have a centered 16-pixel box in the document toolbar.`);
    }
  }
  await runCommand('toggle document sidebar', 'toggle-sidebar');
  await until(() => tabs().length === 1, 'sidebar restored from command palette');

  await runCommand('focus pane divider', 'focus-divider');
  await until(() => document.activeElement === splitHandle(), 'focus on the pane divider');
  const splitter = splitHandle();
  const paneSize = () => Number(splitter.getAttribute('aria-valuenow'));
  key(splitter, 'Home');
  await until(() => paneSize() === Number(splitter.getAttribute('aria-valuemin')), 'minimum Source pane width');
  const minimum = paneSize();
  key(splitter, 'ArrowRight');
  await until(() => paneSize() === minimum + 24, 'keyboard pane resize');
  splitter.setPointerCapture = () => {};
  splitter.dispatchEvent(new PointerEvent('pointerdown', { bubbles: true, pointerId: 2, clientX: 260, button: 0 }));
  splitter.dispatchEvent(new PointerEvent('pointermove', { bubbles: true, pointerId: 2, clientX: 302 }));
  splitter.dispatchEvent(new PointerEvent('lostpointercapture', { bubbles: true, pointerId: 2 }));
  await until(() => paneSize() === minimum + 66 && Math.abs(find('.source-pane').getBoundingClientRect().width - paneSize()) <= 1, 'pointer pane resize');
  await runCommand('reset pane sizes', 'reset-split');
  await until(() => JSON.parse(localStorage.getItem('muvuel.layout')).share === 0.56, 'default split restored');

  const appearance = find('.appearance select');
  appearance.focus();
  const geometry = find('.source-pane').getBoundingClientRect().width;
  for (const option of ['dark', 'light', 'system']) {
    setField(appearance, option);
    const theme = option === 'system' ? (matchMedia('(prefers-color-scheme: dark)').matches ? 'dark' : 'light') : option;
    await until(() => document.documentElement.dataset.theme === theme, `${option} appearance`);
    if (document.activeElement !== appearance || find('.source-pane').getBoundingClientRect().width !== geometry) {
      throw new Error('Changing appearance moved focus or resized the workbench.');
    }
  }
  await until(() => find('.cm-lineNumbers .cm-gutterElement:last-child')?.textContent === '1', 'line 1 in a blank draft');
  const files = new DataTransfer();
  files.items.add(new File(['{\r\n  "same": {\r\n    "value": "inside-fold"\r\n  },\r\n  "same": {\r\n    "value": 2\r\n  },\r\n  "checkpoints": [\r\n    "Zurich", "Basel"\r\n  ],\r\n  "empty": [\r\n  ]\r\n}'], 'folds.json'));
  window.dispatchEvent(new DragEvent('drop', { dataTransfer: files }));
  await until(() => header() === 'folds.json' && find('.cm-lineNumbers .cm-gutterElement:last-child')?.textContent === '13'
    && document.querySelectorAll('.editor-fold[aria-expanded="true"]').length === 4,
    'editable CRLF line numbers');
  const editor = EditorView.findFromDOM(find('.cm-editor'));
  const foldButton = editor.dom.querySelectorAll('.editor-fold[aria-expanded="true"]')[1];
  const centerY = (element) => {
    const { top, height } = element.getBoundingClientRect();
    return top + height / 2;
  };
  const line = editor.contentDOM.querySelectorAll('.cm-line')[1];
  const number = [...editor.dom.querySelectorAll('.cm-lineNumbers .cm-gutterElement')]
    .find(element => element.textContent === '2');
  await until(() => Math.abs(centerY(foldButton) - centerY(line)) <= 1
    && Math.abs(centerY(number) - centerY(line)) <= 1, 'aligned editable fold arrow, line number, and text', true);
  const objectStart = editor.state.doc.line(2).from + 10;
  editor.dispatch({ selection: { anchor: objectStart } });
  editor.focus();
  await until(() => document.activeElement === editor.contentDOM, 'focused editable JSON');
  const foldKey = new KeyboardEvent('keydown', {
    key: mac ? '[' : '{', keyCode: 219, code: 'BracketLeft', bubbles: true, cancelable: true,
    shiftKey: !mac, altKey: mac, metaKey: mac, ctrlKey: !mac,
  });
  editor.contentDOM.dispatchEvent(foldKey);
  await until(() => foldedRanges(editor.state).size === 1 && find('.cm-content .cm-foldPlaceholder'), 'keyboard object fold').catch(error => {
    throw new Error(error.message + ' ' + JSON.stringify({
      prevented: foldKey.defaultPrevented, at: editor.state.selection.main.head, objectStart,
      count: foldedRanges(editor.state).size, platform: navigator.platform,
    }));
  });
  const draft = editor.state.doc.toString();
  editor.dispatch({ selection: { anchor: 0, head: draft.length } });
  const copy = new DataTransfer();
  editor.contentDOM.dispatchEvent(new ClipboardEvent('copy', { bubbles: true, cancelable: true, clipboardData: copy }));
  if (copy.getData('text/plain') !== draft || foldedRanges(editor.state).size !== 1) {
    throw new Error('Copy changed the text or the fold.');
  }
  key(editor.contentDOM, 'f', { metaKey: mac, ctrlKey: !mac });
  await until(() => document.activeElement === find('.find-bar input'), 'Find for the folded draft');
  setField(find('.find-bar input'), 'inside-fold');
  find('.find-bar').requestSubmit();
  await until(() => foldedRanges(editor.state).size === 0 && editor.state.sliceDoc(editor.state.selection.main.from, editor.state.selection.main.to) === 'inside-fold',
    'editable Find unfolds a hidden value');
  await until(() => activeCrumb() === 'value' && find('.breadcrumb-bar .duplicate'), 'ambiguous JSON breadcrumb through a duplicate key');
  find('[aria-label="Structure path"] button[aria-label="Go to same"]').click();
  await until(() => activeCrumb() === 'same' && document.activeElement === find('[role="tree"]'), 'draft JSON breadcrumb navigates to the matching ancestor');
  const draftButtons = editor.dom.querySelectorAll('.editor-fold[aria-expanded="true"]');
  draftButtons[2].click();
  await until(() => foldedRanges(editor.state).size === 1 && editor.contentDOM.textContent.includes('inside-fold'),
    'pointer fold of a separate object with the same key');
  const secondOpening = editor.state.doc.line(5).from + 10;
  editor.dispatch({ changes: { from: secondOpening, to: secondOpening + 1, insert: '[' } });
  await until(() => foldedRanges(editor.state).size === 0 && find('.diagnostic'), 'an invalid object loses its fold');
  if (!undo(editor) || editor.state.doc.toString() !== draft) throw new Error('Undo did not restore the editable source.');
  editor.dom.querySelectorAll('.editor-fold[aria-expanded="true"]')[3].click();
  await until(() => {
    const placeholder = editor.contentDOM.querySelector('.cm-foldPlaceholder');
    return placeholder?.closest('.cm-line').textContent.trim().endsWith(placeholder.textContent + '],');
  }, 'editable array fold keeps its brackets');
  editor.dom.querySelectorAll('.editor-fold[aria-expanded="false"]').item(1).click();
  await until(() => foldedRanges(editor.state).size === 0 && editor.contentDOM.textContent.includes('"Zurich"'),
    'editable array expands to its original contents');

  open().click();
  await until(() => inBranch('root'), 'read-only document');
  key(document.activeElement, 'p', { shiftKey: true, metaKey: mac, ctrlKey: !mac });
  await until(() => document.activeElement === paletteInput(), 'focused command palette');
  setField(paletteInput(), 'focus structure');
  await until(() => find('#command-focus-tree[aria-selected="true"]'), 'matching command');
  key(paletteInput(), 'Enter');
  await until(() => document.activeElement === tree(), 'command focused Structure');
  const preview = find('[aria-label="Formatted preview"]');
  preview.click();
  const rootFold = () => find('[data-fold-button="0"]');
  await until(() => rootFold()?.getAttribute('aria-expanded') === 'true', 'formatted root fold control');
  const rootGutter = rootFold().closest('.source-gutter');
  if (Math.abs(centerY(rootFold()) - centerY(rootGutter.querySelector('[data-line]'))) > 1) {
    throw new Error('The read-only fold arrow and line number are vertically misaligned.');
  }
  rootFold().click();
  await until(() => rootFold()?.getAttribute('aria-expanded') === 'false' && source()?.textContent.trim() === '{…}',
    'formatted fold skips source pages').catch(error => {
      throw new Error(error.message + ' ' + JSON.stringify({
        fold: rootFold()?.outerHTML, text: source()?.textContent.slice(0, 80), chunks: [...source().querySelectorAll('.chunk-start')].map(node => node.dataset.byte),
      }));
    });
  const sourceRange = document.createRange();
  sourceRange.selectNodeContents(source().querySelector('code'));
  const selection = window.getSelection();
  selection.removeAllRanges();
  selection.addRange(sourceRange);
  let copied;
  const clipboard = navigator.clipboard;
  const write = Object.getOwnPropertyDescriptor(clipboard, 'write');
  Object.defineProperty(clipboard, 'write', { configurable: true, value: async ([item]) => {
    copied = await (await item.getType('text/plain')).text();
  } });
  try {
    source().dispatchEvent(new ClipboardEvent('copy', { bubbles: true, cancelable: true }));
    await until(() => copied?.includes('muvuel-smoke-rare'), 'copy of hidden read-only source');
    if (JSON.parse(copied).records.length !== 420) throw new Error('Copy lost folded records.');
  } finally {
    if (write) Object.defineProperty(clipboard, 'write', write);
    else delete clipboard.write;
    selection.removeAllRanges();
  }
  key(document.activeElement, 'f', { metaKey: mac, ctrlKey: !mac });
  await until(() => document.activeElement === find('.find-bar input'), 'focused Find');
  const search = find('.find-bar');
  resultToggle().click();
  setField(search.querySelector('input'), 'muvuel-smoke-rare');
  search.requestSubmit();
  await until(() => find('#find-hit-0 .hit-path')?.textContent === '/records/419/text'
    && find('#find-hit-0 mark')?.textContent === 'muvuel-smoke-rare', 'indexed JSON Find context');
  if (marker()?.textContent === 'muvuel-smoke-rare') throw new Error('Opening Find results moved Source before selection.');
  find('#find-hit-0').click();
  await until(() => marker()?.textContent === 'muvuel-smoke-rare' && inBranch('419'), 'exact Find span and selected record');
  const highlightedText = marker().querySelector('.json-string').firstChild;
  source().focus({ preventScroll: true });
  selection.collapse(highlightedText, 8);
  for (let i = 0; i < 3; i++) selection.modify('extend', 'forward', 'character');
  if (selection.toString() !== 'mok' ||
      getComputedStyle(marker()).backgroundColor === getComputedStyle(marker(), '::selection').backgroundColor) {
    throw new Error('A character selection inside a revealed word must have its own visible highlight.');
  }
  selection.removeAllRanges();
  resultToggle().click();
  await until(() => activeCrumb() === 'text' && find('[aria-label="Structure path"] [aria-label="Go to records"]'),
    'indexed JSON breadcrumb for a distant Find hit');
  if (Number(source().querySelector('[data-line]')?.dataset.line) <= 1) throw new Error('Formatted pages restarted line numbering.');
  if (source().querySelector('[data-source-fold]')) throw new Error('Find left the read-only value hidden.');
  const firstPreviewMark = marker();
  preview.click();
  await until(() => preview.getAttribute('aria-pressed') === 'false' && marker() !== firstPreviewMark && marker()?.textContent === 'muvuel-smoke-rare',
    'raw Find span after opening the formatted fold');
  const original = marker();
  preview.click();
  await until(() => preview.getAttribute('aria-pressed') === 'true' && marker() !== original && marker()?.textContent === 'muvuel-smoke-rare', 'formatted Find span');
  const formatted = marker();
  preview.click();
  await until(() => preview.getAttribute('aria-pressed') === 'false' && marker() !== formatted && marker()?.textContent === 'muvuel-smoke-rare', 'original Find span');
  find('button[aria-label="Open containing records table"]').click();
  await until(() => count().includes('420') && find('.records-path')?.textContent === '/records', 'Records table with its path opened from Find');
  if (find('#records-options')) throw new Error('Records query controls are visible before opening an editor.');
  const seek = find('form[aria-label="Record navigation"]');
  const rowInput = seek.querySelector('input');
  if (rowInput.getBoundingClientRect().width < 100) throw new Error('The row input is too narrow for its text and number controls.');
  setField(rowInput, '401');
  seek.requestSubmit();
  await until(() => find('button[aria-label="Show record 400"]'), 'distant record sought through a virtual window');
  if (find('.records-scroll').querySelectorAll('tbody tr[aria-rowindex]').length >= 50) {
    throw new Error('The virtual Records window mounted too many rows.');
  }
  const divider = find('[role="separator"][aria-label="Resize records table"]');
  const tableHeight = () => find('.records-panel').getBoundingClientRect().height;
  key(divider, 'Home');
  await until(() => divider.getAttribute('aria-valuenow') === divider.getAttribute('aria-valuemin'), 'minimum Records height');
  const height = tableHeight();
  key(divider, 'ArrowUp');
  await until(() => tableHeight() > height, 'keyboard resize of Records');
  await runCommand('add filter', 'add-filter');
  await until(() => document.activeElement?.getAttribute('aria-label') === 'Filter field', 'Add Filter command focuses the field');
  key(document.activeElement, 'Escape');
  await until(() => !find('#records-options') && document.activeElement === recordsControl('Filters'), 'Escape restores the Filters trigger');
  const filter = (await recordsOptions('Filters')).querySelector('form');
  setField(filter.querySelector('[aria-label="Filter field"]'), '/status');
  setField(filter.querySelector('[aria-label="Filter operand"]'), '200');
  filter.requestSubmit();
  find('.find-bar').requestSubmit();
  await until(() => filterChip()?.getAttribute('aria-label').includes('/status Equals JSON 200'), 'active filter in single toolbar');
  await until(() => count().includes('419') && find('.find-bar [role="status"]')?.textContent.includes('1 of 1'),
    'Find and Records finish when submitted together');
  find('button[title="Sort by /n"]').click();
  await until(() => find('th[aria-sort="ascending"]')?.textContent.includes('/n'), 'sorted Records table');
  await until(() => find('.records-head button[aria-label^="Edit sort /n"]'), 'sort shown in toolbar');
  const columns = await recordsOptions('Columns');
  columns.querySelector('[aria-label="Hide column /text"]').click();
  await until(() => !find('button[title="Sort by /text"]'), 'custom column selection');
  const addColumn = (await recordsOptions('Columns')).querySelector('form');
  const longPath = '/staatsangehoerigkeit_internationaler_laendercode_iso';
  setField(addColumn.querySelector('input'), longPath);
  addColumn.requestSubmit();
  const longHeader = () => find(`button[title="Sort by ${longPath}"]`);
  await until(longHeader, 'long Records column title');
  const headerButton = longHeader();
  if (headerButton.getBoundingClientRect().right > headerButton.closest('th').getBoundingClientRect().right
    || headerButton.scrollWidth <= headerButton.clientWidth || getComputedStyle(headerButton).textOverflow !== 'ellipsis') {
    throw new Error('Long column titles must elide inside their own header cell.');
  }
  const views = await recordsOptions('Views');
  setField(views.querySelector('[aria-label="View name"]'), 'Status review');
  views.querySelector('form').requestSubmit();
  await until(() => !find('#records-options'), 'saved combined named view');
  filterChip().click();
  await until(() => document.activeElement?.getAttribute('aria-label') === 'Filter field', 'active filter opens for editing');
  const editing = find('#records-options form');
  setField(editing.querySelector('[aria-label="Filter operand"]'), '404');
  editing.requestSubmit();
  await until(() => filterChip()?.getAttribute('aria-label').endsWith('404'), 'updated existing condition');
  filterChip().click();
  await until(() => find('#records-options'), 'active filter options');
  find('#records-options button[type="button"]').click();
  await until(() => count().includes('420') && !filterChip() && document.activeElement === recordsControl('Filters'), 'removed condition and restored toolbar focus');
  find('button[title="Sort by /n"]').click();
  await until(() => find('th[aria-sort="descending"]'), 'changed sort before applying a view');
  const resetColumns = await recordsOptions('Columns');
  [...resetColumns.querySelectorAll('button')].find(button => button.textContent === 'Reset columns').click();
  await until(() => find('button[title="Sort by /text"]'), 'reset columns before applying a view');
  await runCommand('apply records view', 'apply-records-view');
  await until(() => find('#command-records-view-0[aria-selected="true"]')?.textContent.trim() === 'Status review', 'Records view in command palette');
  key(paletteInput(), 'Enter');
  await until(() => count().includes('419') && find('th[aria-sort="ascending"]')?.textContent.includes('/n')
    && !find('button[title="Sort by /text"]'), 'palette applied the view’s filter, sort and columns together');
  const saved = await recordsOptions('Views');
  [...saved.querySelectorAll('button')].find(button => button.textContent === 'Status review').click();
  await until(() => !find('#records-options') && document.activeElement === recordsControl('Views'), 'applied named view from Records toolbar');
  find('button[aria-label="Show record 1"]').click();
  await until(() => marker()?.textContent.includes('"n":1') && activeCrumb() === '1', 'record reveal in read-only Source and Structure');
  await runCommand('export matching rows', 'export-rows');
  await until(() => count().includes('Exported matching rows'), 'completed Records export from the palette');
  const exportOptions = await recordsOptions('Export');
  [...exportOptions.querySelectorAll('button')].find(button => button.textContent === 'Export CSV…').click();
  await until(() => count().includes('Exported matching rows'), 'completed CSV export from Records');
  await runCommand('export matching rows as xlsx', 'export-rows-xlsx');
  await until(() => count().includes('Exported matching rows'), 'completed XLSX export from the palette');

  const jsonTab = tabs().find(tab => tab.querySelector('.tab-label').title === 'records.json').querySelector('.tab-label');
  function dropText(name, text) {
    const payload = new DataTransfer();
    payload.items.add(new File([text], name));
    window.dispatchEvent(new DragEvent('drop', { dataTransfer: payload }));
  }
  const navigationDraft = '{\r\n  "records": [{"amount":2E+1},{"amount":1.0,"dup":"first","dup":"second"}]\r\n}';
  dropText('Cross-view.json', navigationDraft);
  await until(() => header() === 'Cross-view.json' && find('[role="treeitem"]'), 'cross-view JSON draft');
  setField(viewPicker(), 'source');
  await until(() => !find('[role="tree"]') && viewPicker().value === 'source', 'the view picker opens Source');
  viewShortcut('5');
  await until(() => find('[role="tree"]') && splitHandle() && viewPicker().value === 'split', 'the Split shortcut opens both panes');
  const navigationEditor = EditorView.findFromDOM(find('.cm-editor'));
  const locateText = (text) => navigationEditor.dispatch({ selection: { anchor: navigationEditor.state.doc.toString().indexOf(text) } });
  const action = (label, parent = document) => [...parent.querySelectorAll('button')].find(button => button.textContent.trim() === label);
  locateText('1.0');
  viewShortcut('1');
  await until(() => selectedTreeValue() === '1.0' && document.activeElement === find('[role="tree"]'), 'Source caret revealed by the Structure shortcut');
  action('Replace value').click();
  await until(() => find('.structure-edit textarea'), 'Structure edit form');
  const editForm = find('.structure-edit');
  setField(editForm.querySelector('textarea'), 'oops');
  editForm.requestSubmit();
  await until(() => editForm.querySelector('[role="alert"]')?.textContent.includes('valid JSON'), 'invalid Structure edit rejected');
  setField(editForm.querySelector('textarea'), '7.00e0');
  editForm.requestSubmit();
  await until(() => selectedTreeValue() === '7.00e0', 'Structure edit revealed in the new revision');
  viewShortcut('2');
  await until(() => find('.source-pane:not(.hidden)') && document.activeElement === navigationEditor.contentDOM, 'Source focused after the edit');
  await until(() => find('.save-status')?.textContent === 'Saved locally', 'Structure edit saved');
  const editedDraft = (await invoke('load_session')).tabs.find(tab => tab.title === 'Cross-view.json');
  if (editedDraft.source !== navigationDraft.replace('1.0', '7.00e0')) throw new Error('Structure editing changed bytes outside the target value.');
  key(navigationEditor.contentDOM, 'z', { metaKey: mac, ctrlKey: !mac });
  await until(() => navigationEditor.state.doc.toString().includes('"amount":1.0'), 'Source undoes the Structure edit');
  locateText('1.0');
  viewShortcut('3');
  await until(() => find('button[title="1.0"][aria-current="true"]'), 'Records shortcut locates the selected cell').catch(error => {
    throw new Error(error.message + ' ' + JSON.stringify({
      notice: find('.notice')?.textContent, records: count(), selection: navigationEditor.state.selection.main.from,
      rows: [...document.querySelectorAll('.records-scroll tbody button')].map(button => [button.title, button.getAttribute('aria-current')]),
    }));
  });
  find('button[title="2E+1"]').click();
  await until(() => {
    const { from, to } = navigationEditor.state.selection.main;
    return selectedTreeValue() === '2E+1' && navigationEditor.state.sliceDoc(from, to) === '2E+1';
  }, 'cell reveal in draft Source and Structure');
  find('button[title="Sort by /amount"]').click();
  await until(() => find('.records-scroll tbody tr button[aria-label^="Show record"]')?.getAttribute('aria-label') === 'Show record 1',
    'Records sorted by amount');
  const navigationFilter = (await recordsOptions('Filters')).querySelector('form');
  setField(navigationFilter.querySelector('[aria-label="Filter field"]'), '/amount');
  setField(navigationFilter.querySelector('[aria-label="Filter operation"]'), 'greater');
  setField(navigationFilter.querySelector('[aria-label="Filter operand"]'), '10');
  navigationFilter.requestSubmit();
  await until(() => count().includes('1 row'), 'filter applied to cross-view Records');
  viewShortcut('2');
  locateText('"second"');
  viewShortcut('4');
  await until(() => find('.graph-node code')?.textContent === '"second"' && document.activeElement === find('.graph-toolbar h2'),
    'Graph opens at the selected duplicate occurrence');
  action('Show in Structure', find('.graph-node')).click();
  await until(() => selectedTreeValue() === '"second"', 'Graph points to the right duplicate Structure node');
  viewShortcut('3');
  await until(() => count().includes('Selected record is filtered out') && filterChip(), 'opening Records preserves the filter and explains the missing row');
  find('[aria-label="Close Cross-view.json"]').click();

  const xml = '<invoice xmlns="urn:invoice"><item status="yes" id="02" value="A&amp;B"/><item status="yes" id="001"/><item status="no" id="10"/></invoice>';
  dropText('invoice.xml', xml);
  await until(() => header() === 'invoice.xml' && find('[aria-label="Set format"]')?.textContent === 'XML'
    && !find('[aria-label="Formatted preview"]').disabled, 'editable XML detected and indexed');
  const visibleEditor = () => EditorView.findFromDOM(find('.source-editor:not([hidden]) .cm-editor'));
  const selectedXml = () => {
    const state = visibleEditor().state;
    return state.sliceDoc(state.selection.main.from, state.selection.main.to);
  };
  find('[aria-label="Find in document"]').click();
  await until(() => document.activeElement === find('.find-bar input'), 'XML Find');
  resultToggle().click();
  setField(find('.find-bar input'), 'A&B');
  find('.find-bar').requestSubmit();
  await until(() => find('#find-hit-0 mark')?.textContent === 'A&amp;B'
    && find('#find-hit-0 .hit-path')?.textContent === '/Q{urn:invoice}invoice[1]/Q{urn:invoice}item[1]/@value',
  'namespace-aware Find path and original escaped snippet');
  findResults().focus();
  key(findResults(), 'Enter');
  await until(() => selectedXml() === 'A&amp;B' && find('[role="treeitem"][aria-selected="true"] .node-label')?.textContent === '@value',
    'escaped XML attribute match and Structure selection');
  resultToggle().click();
  const xmlPreview = find('[aria-label="Formatted preview"]');
  xmlPreview.click();
  await until(() => xmlPreview.getAttribute('aria-pressed') === 'true' && selectedXml() === 'A&amp;B'
    && visibleEditor().state.doc.lines > 1, 'XML preview retains original match');
  xmlPreview.click();
  await until(() => xmlPreview.getAttribute('aria-pressed') === 'false' && selectedXml() === 'A&amp;B'
    && visibleEditor().state.doc.toString() === xml, 'original XML draft retains exact text');
  find('[aria-label="Structure path"] [aria-label="Go to Q{urn:invoice}item[1]"]').click();
  await until(() => activeCrumb() === 'Q{urn:invoice}item[1]' && document.activeElement === find('[role="tree"]'),
    'XML breadcrumb navigates to the namespace-aware ancestor');
  find('.inspector button[aria-label="Open records table"]').click();
  await until(() => count().includes('3 rows') && find('.records-path')?.textContent === '/Q{urn:invoice}invoice[1]/Q{urn:invoice}item',
    'XML sibling Records with namespace-aware group path');
  const xmlFilter = (await recordsOptions('Filters')).querySelector('form');
  setField(xmlFilter.querySelector('[aria-label="Filter field"]'), '@status');
  setField(xmlFilter.querySelector('[aria-label="Filter operation"]'), 'equals');
  setField(xmlFilter.querySelector('[aria-label="Filter operand"]'), 'no');
  xmlFilter.requestSubmit();
  await until(() => count().includes('Updating') && find('button[aria-label="Show record 0"]'), 'previous XML rows remain visible while the draft query is pending');
  filterChip().click();
  await until(() => find('#records-options form'), 'editor for the pending filter');
  const latest = find('#records-options form');
  setField(latest.querySelector('[aria-label="Filter operand"]'), 'yes');
  latest.requestSubmit();
  await until(() => count().includes('2 rows'), 'XML text filtering');
  find('button[title="Sort by /@id"]').click();
  await until(() => find('.records-scroll tbody tr[aria-rowindex]')?.textContent.includes('001'), 'XML text sort preserves identifier spelling');
  find('button[aria-label="Show record 1"]').click();
  await until(() => selectedXml() === '<item status="yes" id="001"/>', 'XML record reveals exact element');
  find('button[aria-label="Close records table"]').click();
  const attribute = () => [...document.querySelectorAll('[role="treeitem"] .node-label')]
    .find(label => label.textContent === '@value')?.closest('[role="treeitem"]');
  await until(attribute, 'XML attribute after closing the Records table');
  const xmlAttribute = attribute();
  xmlAttribute.click();
  await until(() => xmlAttribute.getAttribute('aria-selected') === 'true'
    && selectedXml() === 'value="A&amp;B"', 'selected XML attribute before relaunch');

  const dense = '<feed>' + '<entry id="007"><value>' + 'x'.repeat(40) + '</value></entry>';
  const opening = performance.now();
  dropText('dense.xml', dense + dense.slice(6).repeat(20000) + '</feed>');
  await until(() => header() === 'dense.xml' && source(), 'first paged XML source window', true);
  const firstWindowMs = Number((performance.now() - opening).toFixed(1));
  await until(() => find('button[aria-label="Open children of feed"]'), 'paged XML Structure');
  find('button[aria-label="Open children of feed"]').click();
  await until(() => inBranch('feed') && tree().querySelectorAll('.row-reveal').length > 1, 'indexed XML entries');
  const timings = await sample('XML source jump on dense fixture', index => {
    const before = marker();
    return measure(() => tree().querySelectorAll('.row-reveal')[index % 2].click(),
      () => marker() && marker() !== before, 'XML source range');
  });
  const scrolling = await sample('XML Structure scroll across windows', index => {
    const row = index % 2 ? 1 : 201;
    return measure(() => { tree().scrollTop = (row - 1) * 36; },
      () => [...tree().querySelectorAll('.row-reveal')].some(button => button.title.endsWith(`entry[${row}]`)),
      'requested XML sibling');
  });
  const denseTab = tabs().find(tab => tab.querySelector('.tab-label').title === 'dense.xml').querySelector('.tab-label');
  const invoiceTab = tabs().find(tab => tab.querySelector('.tab-label').title === 'invoice.xml').querySelector('.tab-label');
  const switching = await sample('Switch to loaded XML tab', async () => {
    invoiceTab.click();
    await until(() => header() === 'invoice.xml', 'XML draft tab', true);
    return measure(() => denseTab.click(), () => inBranch('feed') && source(), 'loaded XML tab');
  });
  await emit('navigation-benchmark', { firstWindowMs, results: [timings, scrolling, switching] });

  find('button[aria-label="Find in document"]').click();
  await until(() => find('.find-bar input'), 'Find on indexed XML');
  resultToggle().click();
  setField(find('.find-bar input'), '007');
  find('.find-bar').requestSubmit();
  await until(() => find('#find-hit-0 mark')?.textContent === '007'
    && find('#find-hit-0 .hit-path')?.textContent === '/feed[1]/entry[1]/@id'
    && find('.find-bar [role="status"]')?.textContent.includes('Partial'), 'first bounded Find result batch');
  const list = findResults();
  list.focus();
  key(list, 'End');
  await until(() => find('#find-hit-4095 .hit-path')?.textContent === '/feed[1]/entry[4096]/@id', 'virtual last Find result');
  if (list.querySelectorAll('[role="option"]').length > 12) throw new Error('The Find list mounted too many rows.');
  key(list, 'Enter');
  await until(() => marker()?.textContent === '007' && inBranch('entry'), 'keyboard reveal of distant result');
  await until(() => activeCrumb() === '@id' && find('[aria-label="Go to entry[4096]"]'), 'indexed XML breadcrumb shows the selected repeated sibling');
  find('[aria-label="Structure path"] [aria-label="Go to feed[1]"]').click();
  await until(() => inBranch('feed') && activeCrumb() === 'feed[1]' && document.activeElement === tree(), 'indexed XML breadcrumb navigates to an ancestor');
  [...document.querySelectorAll('.find-bar button')].find(button => button.textContent === 'Find more').click();
  await until(() => find('#find-hit-0 .hit-path')?.textContent === '/feed[1]/entry[4097]/@id', 'Find continuation');
  setField(find('.find-bar input'), 'xxxxxxxx');
  find('.find-bar').requestSubmit();
  setField(find('.find-bar input'), 'no-such-xml-match');
  find('.find-bar').requestSubmit();
  await until(() => find('.find-bar [role="status"]')?.textContent.includes('0 matches') && !findResults(), 'superseded Find results discarded');

  await emit('tauri://drag-drop', { paths: [mode.get('diskXml')], position: { x: 0, y: 0 } });
  await until(() => header() === 'disk-only.xml' && find('.read-only')?.textContent === 'Text only'
    && find('[aria-label="Byte number"]') && source()?.textContent.includes('muvuel-disk-xml'),
  'over-budget XML text-only view');
  find('button[aria-label="Find in document"]').click();
  await until(() => find('form[aria-label="Find in document"]'), 'Find in text-only XML');
  const diskSearch = find('form[aria-label="Find in document"]');
  resultToggle().click();
  setField(diskSearch.querySelector('input'), 'muvuel-disk-xml');
  diskSearch.requestSubmit();
  await until(() => find('#find-hit-0 .hit-path')?.textContent.startsWith('Byte ')
    && find('#find-hit-0 mark')?.textContent === 'muvuel-disk-xml', 'bounded disk Find snippet and byte offset');
  find('#find-hit-0').click();
  await until(() => marker()?.textContent === 'muvuel-disk-xml', 'literal Find in disk-backed XML');

  dropText('partial.json', '{"rows":[' + '{"id":1},'.repeat(300000) + '{"id":2}]}');
  await until(() => header() === 'partial.json' && find('button[aria-label="Open records table for rows"]'), 'partial Records fixture indexed');
  find('button[aria-label="Open records table for rows"]').click();
  await until(() => count().includes('300,000') && count().includes('Partial'), 'bounded Records results labelled partial')
    .catch(error => { throw new Error(error.message + ' (status: ' + count().trim() + ')'); });
  const partialExport = await recordsOptions('Export');
  if ([...partialExport.querySelectorAll('button')].some(button => !button.disabled)
    || !partialExport.textContent.includes('require a complete result')) {
    throw new Error('Partial Records must not be copyable or exportable as complete.');
  }
  key(document.activeElement, 'Escape');
  await until(() => document.activeElement === recordsControl('Export'), 'Export returns focus after dismissal');

  const diskJson = mode.get('diskXml').replace(/disk-only\.xml$/, 'disk-structure.json');
  await emit('tauri://drag-drop', { paths: [diskJson], position: { x: 0, y: 0 } });
  await until(() => header() === 'disk-structure.json' && source(), 'source for dense JSON');
  await until(() => find('.read-only')?.textContent === 'Disk-backed Structure' && inBranch('root'), 'disk-backed JSON tree');
  const diskSeek = find('[aria-label="Go to row number"]');
  setField(diskSeek, '4200000');
  diskSeek.form.requestSubmit();
  const lastDiskRow = () => [...tree()?.querySelectorAll('.row-reveal') ?? []]
    .find(row => row.querySelector('.node-label')?.textContent === '4199999');
  await until(lastDiskRow, 'final row of the disk-backed array');
  lastDiskRow().click();
  await until(() => marker()?.textContent === '42567', 'disk-backed JSON source jump');
  viewShortcut('4');
  await until(() => find('.graph-node code')?.textContent === '42567', 'Graph centered at the disk-backed selection');
  action('Document root', find('.graph-toolbar')).click();
  await until(() => find('.graph-pages')?.textContent.includes('1–10'), 'bounded first page of disk-backed Graph');
  action('Next children', find('.graph-pages')).click();
  await until(() => find('.graph-pages')?.textContent.includes('11–20'), 'another page of disk-backed Graph children');
  viewShortcut('2');
  await until(() => !find('.graph-pane') && source(), 'leave the paged Graph for Source');
  viewShortcut('4');
  await until(() => find('.graph-pages')?.textContent.includes('11–20'), 'return to the same Graph page');
  action('Show in Structure', [...document.querySelectorAll('.graph-node')].find(node => node.querySelector('.node-name span')?.textContent === '10')).click();
  await until(() => find('.large-row[aria-current="true"] .node-label')?.textContent === '10', 'Graph reveals its disk-backed Structure row');
  const denseJsonTab = tabs().find(tab => tab.querySelector('.tab-label').title === 'disk-structure.json');
  denseJsonTab.querySelector('button[aria-label^="Close "]').click();

  const csvPath = mode.get('diskXml').replace(/disk-only\.xml$/, 'places.csv');
  await emit('tauri://drag-drop', { paths: [csvPath], position: { x: 0, y: 0 } });
  await until(() => header() === 'places.csv' && find('button[title="Sort by /Postcode"]')
    && find('button[title=\'"00123"\']'), 'native CSV drop with exact cell text');
  find('button[title=\'"00123"\']').click();
  await until(() => marker()?.textContent === '"00123"', 'CSV cell reveal in imported source');

  const workbookBytes = Uint8Array.from(atob(workbookUrl.split(',')[1]), (byte) => byte.charCodeAt(0));
  dropText('dropped.xlsx', workbookBytes);
  await until(() => header() === 'dropped.xlsx' && find('button[title="Sort by /Place"]'), 'binary XLSX drop');
  find('button[aria-label="Close dropped.xlsx"]').click();

  const workbookPath = mode.get('diskXml').replace(/disk-only\.xml$/, 'places.XLSX');
  await emit('tauri://drag-drop', { paths: [workbookPath], position: { x: 0, y: 0 } });
  await until(() => header() === 'places.XLSX' && find('[aria-label="Set format"]')?.textContent === 'XLSX'
    && find(`button[title='"00123"']`) && find('button[aria-label="Open records table for Totals"]'),
  'native XLSX drop with the first populated worksheet and a list of sheets');
  find('button[aria-label="Open records table for Totals"]').click();
  await until(() => find('button[title="12.5"]'), 'Records for the second populated XLSX worksheet');

  dropText('capture.har', '\uFEFF' + JSON.stringify({ log: { version: '1.2', entries: [
    { request: { method: 'GET', url: 'https://example.test/records' }, response: { status: 204 }, time: 12.5 },
  ] } }));
  await until(() => header() === 'capture.har' && find('button[title="Sort by /request/url"]')
    && find('button[title="Sort by /response/status"]') && find('button[title="204"]'), 'HAR request table with BOM');
  find('button[title="204"]').click();
  await until(() => marker()?.textContent === '204', 'HAR table reveals the original response status');

  find('button[aria-label="Close partial.json"]').click();
  jsonTab.click();
  await until(() => header() === 'records.json' && marker() && count().includes('419'), 'final JSON workspace');
  const showPalette = () => find('button[aria-label="Command Palette"]').click();
  showPalette();
  await until(() => paletteInput()?.getAttribute('aria-activedescendant'), 'normal palette recents');
  const mostRecent = paletteInput().getAttribute('aria-activedescendant');
  find('dialog[open] .palette-head button').click();
  await runCommand('new private tab', 'new-private-tab');
  await until(() => find('.document-title .private-mark') && header() === 'Untitled', 'private draft');
  const privateDraft = find('.document-tab.current .tab-label');

  const nativePrivateTitle = privateMarker + '.csv';
  const nativePrivatePath = mode.get('diskXml').replace(/disk-only\.xml$/, nativePrivateTitle);
  await emit('tauri://drag-drop', { paths: [nativePrivatePath], position: { x: 0, y: 0 } });
  await until(() => header() === nativePrivateTitle && find('.document-title .private-mark')
    && find('button[title="Sort by /status"]'), 'private native CSV import');
  await runCommand('find in document', 'find');
  await until(() => find('.find-bar'), 'private Find form');
  const privateFind = find('.find-bar');
  setField(privateFind.querySelector('input'), privateMarker + '-payload');
  privateFind.requestSubmit();
  await until(() => privateFind.querySelector('[role="status"]')?.textContent.includes('1 of 1'), 'private Find match');
  const privateFilter = (await recordsOptions('Filters')).querySelector('form');
  setField(privateFilter.querySelector('[aria-label="Filter field"]'), '/status');
  setField(privateFilter.querySelector('[aria-label="Filter operand"]'), JSON.stringify(privateMarker + '-filter'));
  privateFilter.requestSubmit();
  await until(() => filterChip()?.getAttribute('aria-label').includes(privateMarker + '-filter')
    && count().startsWith('1 row'), 'private Records filter');
  const privateFile = find('.document-tab.current');
  const privateTabId = privateFile.dataset.tab;

  privateDraft.click();
  await until(() => header() === 'Untitled' && find('.source-editor .cm-editor'), 'private draft editor');
  const privateEditable = EditorView.findFromDOM(find('.source-editor .cm-editor'));
  privateEditable.dispatch({ changes: { from: 0, insert: JSON.stringify({ text: privateMarker + '-draft' }) } });
  viewShortcut('4');
  await until(() => [...document.querySelectorAll('.graph-node code')].some(code => code.textContent.includes(privateMarker + '-draft')),
    'private draft has its own Graph');
  viewShortcut('2');
  await until(() => !find('.graph-pane') && document.activeElement === privateEditable.contentDOM, 'leave the private Graph for Source');
  const paste = new DataTransfer();
  paste.setData('text/plain', JSON.stringify({ text: privateMarker + '-paste', padding: 'x'.repeat(1024 * 1024) }));
  find('.source-editor .cm-content').dispatchEvent(new ClipboardEvent('paste', { bubbles: true, cancelable: true, clipboardData: paste }));
  await until(() => header() === 'Pasted JSON' && find('.document-title .private-mark')
    && find('.read-only')?.textContent === 'Read-only', 'large private paste');
  const privateDraftTab = privateDraft.closest('.document-tab');
  privateDraftTab.querySelector('button[aria-label^="Close "]').click();
  await until(() => !privateDraftTab.isConnected, 'closed private draft with its navigation');

  jsonTab.click();
  await runCommand('switch tab', 'switch-tab');
  await until(() => find(`#command-tab-${privateTabId}`), 'private tab in the switch picker');
  find(`#command-tab-${privateTabId}`).click();
  await until(() => header() === nativePrivateTitle && filterChip()?.getAttribute('aria-label').includes(privateMarker), 'private query retained in memory');
  jsonTab.click();
  showPalette();
  await until(() => paletteInput()?.getAttribute('aria-activedescendant') === mostRecent, 'private commands excluded from normal palette recents');
  find('dialog[open] .palette-head button').click();

  sidebarToggle().click();
  await until(() => sidebarToggle().getAttribute('aria-expanded') === 'false' && splitHandle(), 'collapsed sidebar before relaunch');
  key(splitHandle(), 'End');
  await until(() => splitHandle().getAttribute('aria-valuenow') === splitHandle().getAttribute('aria-valuemax'), 'wide Source pane before relaunch');
  await runCommand('switch tab', 'switch-tab');
  await until(() => find(`#command-tab-${privateTabId}`), 'private tab available before quitting');
  find(`#command-tab-${privateTabId}`).click();
  await until(() => header() === nativePrivateTitle && find('.save-status')?.textContent === 'Private · session only', 'private tab active at quit');
  sidebarToggle().click();
  await until(() => sidebarToggle().getAttribute('aria-expanded') === 'true', 'sidebar opened during private work');
  if (!JSON.parse(localStorage.getItem('muvuel.layout')).collapsed) {
    throw new Error('A private layout change was saved.');
  }
}

const mode = new URL(import.meta.url).searchParams;
if (mode.has('smoke') || mode.has('restore')) {
  try {
    await smoke(mode.has('restore'));
    await emit('desktop-smoke', true);
  } catch (error) {
    await emit('desktop-smoke', { error: String(error), stack: error instanceof Error ? error.stack : undefined });
  }
} else {
  try {
    const report = mode.has('analysis') ? await benchmarkAnalysis() : await benchmark();
    console.table(report.results);
    await emit('navigation-benchmark', report);
  } catch (error) {
    await emit('navigation-benchmark', { error: String(error), stack: error instanceof Error ? error.stack : undefined });
  }
}
