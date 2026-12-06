import { invoke } from '@tauri-apps/api/core';
import { emit } from '@tauri-apps/api/event';
import { EditorView } from '@codemirror/view';
import { foldedRanges } from '@codemirror/language';

const privateMarker = 'muvuel-private-smoke';
const trials = 20;
const warmups = 3;
const frame = () => new Promise((resolve) => requestAnimationFrame(resolve));
const delay = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
const find = (selector) => document.querySelector(selector);
const open = () => find('button[aria-label="Open file"]');
const tree = () => find('section[aria-label="Read-only structure"] .tree-scroll');
const marker = () => find('section[aria-label="Read-only JSON"] mark');
const source = () => find('section[aria-label="Read-only JSON"] .large-source');
const tabs = () => [...document.querySelectorAll('.document-tab')];
const branch = () => find('nav[aria-label="Current branch"] .branch-name')?.textContent.trim();
const inBranch = (name) => branch() === name && tree()?.getAttribute('aria-busy') === 'false';
const sourcePane = () => find('button[aria-label="JSON pane"]');
const paletteInput = () => find('dialog[open] input[role="combobox"]');
const mac = /Mac/.test(navigator.platform);

function key(target, key, modifiers = {}) {
  target.dispatchEvent(new KeyboardEvent('keydown', { key, bubbles: true, cancelable: true, ...modifiers }));
}

async function until(predicate, description) {
  const deadline = performance.now() + 15_000;
  while (performance.now() < deadline) {
    if (mode.has('smoke') || mode.has('restore')) await delay(16);
    else await frame();
    if (predicate()) return;
  }
  throw new Error(`Timed out waiting for ${description}`);
}

async function measure(action, complete, description) {
  const start = performance.now();
  action();
  await until(complete, description);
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
  sourcePane().click();
  await until(() => !source(), 'structure only');
  if (wide) {
    const type = find('.row-reveal[title="Show type in JSON"]');
    const { right, top, height } = type.closest('.large-row').getBoundingClientRect();
    if (document.elementFromPoint(right - 4, top + height / 2)?.closest('button') !== type) {
      throw new Error('The row action did not cover the space beside the value.');
    }
    type.click();
    await until(() => marker()?.querySelector('.json-key')?.textContent === '"type"' &&
      marker()?.querySelector('.json-string')?.textContent === '"FeatureCollection"', 'the highlighted GeoJSON entry');
    if (getComputedStyle(marker().querySelector('.json-key')).color === getComputedStyle(marker().querySelector('.json-string')).color ||
        type.closest('.large-row').getAttribute('aria-current') !== 'true') throw new Error('Show in JSON did not link the row to its colored entry.');
    sourcePane().click();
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
  sourcePane().click();
  await until(() => marker(), 'source beside structure');
  results.push(await sample('Toggle source pane beside structure', (index) => {
    const show = index % 2 === 1;
    return measure(() => sourcePane().click(), () => inBranch(browseBranch) && Boolean(marker()) === show,
      show ? 'both panes' : 'structure only');
  }));
  if (!marker()) {
    sourcePane().click();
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
  submitFind('muvuel-bench-rare');
  await until(() => findStatus().includes('1 of 1') && marker()?.textContent === 'muvuel-bench-rare', 'a rare match outside the initial source page');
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
    containingTable().click();
    await until(() => recordStatus().includes('100,000'), 'the containing table from the read-only match');
    find('[aria-label="Close records table"]').click();
    for (const name of ['records', 'root']) {
      find('nav[aria-label="Current branch"] button').click();
      await until(() => inBranch(name), 'the parent branch');
    }
  }
  submitFind('muvuel-bench-cancel');
  await until(() => find('.find-bar')?.textContent.includes('Cancel'), 'a cancellable Find job');
  [...find('.find-bar').querySelectorAll('button')].find((button) => button.textContent === 'Cancel').click();
  await until(() => findStatus().includes('Search cancelled'), 'cancelled Find');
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
    const filter = find('form[aria-label="Filter records"]');
    setField(filter.querySelector('[aria-label="Filter field"]'), '/status');
    setField(filter.querySelector('select'), 'greaterEqual');
    const filtered = [];
    results.push(await sample('Source jump while starting a typed filter', async (trial) => {
      const reset = find('button[title="Remove this filter"]');
      if (reset) {
        reset.click();
        await until(() => recordStatus().includes('100,000'), 'the unfiltered table');
      }
      setField(filter.querySelector('[aria-label="Filter operand"]'), '500');
      const start = performance.now();
      filter.requestSubmit();
      const navigation = await jump('filtering');
      await until(() => recordStatus().includes('50,000'), 'the typed filter result');
      if (trial >= warmups) filtered.push(performance.now() - start);
      return navigation;
    }));
    results.push(summarize('Typed filter first page and final count', filtered));
    const sort = find('form[aria-label="Sort records"]');
    setField(sort.querySelector('input'), '/n');
    const sorted = [];
    results.push(await sample('Source jump while starting a sort', async (trial) => {
      const descending = trial % 2 === 0;
      const direction = sort.querySelector('select');
      const option = [...direction.options].find((option) => option.textContent === (descending ? 'Descending' : 'Ascending'));
      setField(direction, option.value);
      const start = performance.now();
      sort.requestSubmit();
      const navigation = await jump('sorting');
      const record = descending ? '99999' : '1';
      await until(() => recordRows()[0]?.querySelector('th button')?.getAttribute('aria-label') === 'Show record ' + record, 'the sorted records');
      if (trial >= warmups) sorted.push(performance.now() - start);
      return navigation;
    }));
    results.push(summarize('Stable sort first page and final count', sorted));
    const initial = tabs()[0].querySelector('.tab-label');
    const fixture = tabs()[1].querySelector('.tab-label');
    initial.click();
    await until(() => find('.cm-editor') && !find('.records-panel'), 'independent scratch tab');
    fixture.click();
    await until(() => recordStatus().includes('50,000') && recordRows().length > 0, 'restored table for original tab');
    await until(() => find('.save-status')?.textContent === 'Saved locally', 'the saved workspace');
    const workspace = await invoke('load_session');
    const saved = workspace.tabs.find((tab) => tab.table);
    if (saved?.table.query.sort?.field[0] !== 'n' || saved?.table.query.filters[0]?.operand !== '500'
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
  return { fixture, webview: navigator.userAgent, results };
}

async function smoke(restoring) {
  await until(() => open() && !open().disabled, 'the workbench');
  const count = () => find('.records-head [role="status"]')?.textContent ?? '';
  const header = () => find('.document-title h1')?.textContent;
  if (restoring) {
    await until(() => header() === 'records.json' && marker() && count().includes('419'), 'restored document, JSON pane, and Records table');
    const workspace = await invoke('load_session');
    if (JSON.stringify(workspace).includes(privateMarker) || workspace.tabs.some(tab => tab.privateTab)) {
      throw new Error('Private work was present after relaunch.');
    }
    const tab = workspace.tabs.find((tab) => tab.id === workspace.activeId);
    if (tab.cursor === 0 || tab.table.query.sort.field[0] !== 'n' || tab.table.query.filters[0].operand !== '200') {
      throw new Error('The saved selection, sort, or filter was lost.');
    }
    return;
  }
  const files = new DataTransfer();
  files.items.add(new File(['{\r\n  "same": {\r\n    "value": "inside-fold"\r\n  },\r\n  "same": {\r\n    "value": 2\r\n  },\r\n  "checkpoints": [\r\n    "Zurich", "Basel"\r\n  ],\r\n  "empty": [\r\n  ]\r\n}'], 'folds.json'));
  window.dispatchEvent(new DragEvent('drop', { dataTransfer: files }));
  await until(() => header() === 'folds.json' && find('.cm-lineNumbers .cm-gutterElement:last-child')?.textContent === '13'
    && document.querySelectorAll('.editor-fold[aria-expanded="true"]').length === 4,
    'editable CRLF line numbers');
  const foldEditor = EditorView.findFromDOM(find('.cm-editor'));
  foldEditor.coordsAtPos(foldEditor.state.doc.line(8).from);
  foldEditor.dom.querySelectorAll('.editor-fold[aria-expanded="true"]')[3].click();
  await until(() => {
    const placeholder = foldEditor.contentDOM.querySelector('.cm-foldPlaceholder');
    return placeholder?.closest('.cm-line').textContent.trim().endsWith(placeholder.textContent + '],');
  }, 'editable array fold keeps its brackets');
  foldEditor.coordsAtPos(foldEditor.state.doc.line(8).from);
  foldEditor.dom.querySelectorAll('.editor-fold[aria-expanded="false"]').item(1).click();
  await until(() => foldedRanges(foldEditor.state).size === 0 && foldEditor.contentDOM.textContent.includes('"Zurich"'),
    'editable array expands to its original contents');

  open().click();
  await until(() => inBranch('root'), 'read-only document');
  key(document.activeElement, 'p', { shiftKey: true, metaKey: mac, ctrlKey: !mac });
  await until(() => document.activeElement === paletteInput(), 'focused command palette');
  setField(paletteInput(), 'focus structure');
  await until(() => find('#command-focus-tree[aria-selected="true"]'), 'matching command');
  key(paletteInput(), 'Enter');
  await until(() => document.activeElement === tree(), 'command focused Structure');
  key(document.activeElement, 'f', { metaKey: mac, ctrlKey: !mac });
  await until(() => document.activeElement === find('.find-bar input'), 'focused Find');
  const search = find('.find-bar');
  setField(search.querySelector('input'), 'muvuel-smoke-rare');
  search.requestSubmit();
  await until(() => marker()?.textContent === 'muvuel-smoke-rare' && inBranch('419'), 'exact Find span and selected record');
  const preview = find('[aria-label="Formatted preview"]');
  const original = marker();
  preview.click();
  await until(() => preview.getAttribute('aria-pressed') === 'true' && marker() !== original && marker()?.textContent === 'muvuel-smoke-rare', 'formatted Find span');
  const formatted = marker();
  preview.click();
  await until(() => preview.getAttribute('aria-pressed') === 'false' && marker() !== formatted && marker()?.textContent === 'muvuel-smoke-rare', 'original Find span');
  find('button[aria-label="Open containing records table"]').click();
  await until(() => count().includes('420'), 'Records table opened from Find');
  const seek = find('form[aria-label="Record navigation"]');
  setField(seek.querySelector('input'), '401');
  seek.requestSubmit();
  await until(() => find('button[aria-label="Show record 400"]'), 'distant record sought through a virtual window');
  if (find('.records-scroll').querySelectorAll('tbody tr[aria-rowindex]').length >= 50) {
    throw new Error('The virtual Records window mounted too many rows.');
  }
  const divider = find('[role="separator"][aria-label="Resize records table"]');
  const tableHeight = () => find('.records-panel').getBoundingClientRect().height;
  const height = tableHeight();
  key(divider, 'ArrowUp');
  await until(() => tableHeight() > height, 'keyboard resize of Records');
  const filter = find('form[aria-label="Filter records"]');
  setField(filter.querySelector('[aria-label="Filter field"]'), '/status');
  setField(filter.querySelector('[aria-label="Filter operand"]'), '200');
  filter.requestSubmit();
  await until(() => find('button[title="Remove this filter"]'), 'applied typed filter');
  await until(() => count().includes('419'), 'filtered Records table');
  find('button[title="Sort by /n"]').click();
  await until(() => find('th[aria-sort="ascending"]')?.textContent.includes('/n'), 'sorted Records table');
  find('button[aria-label="Show record 1"]').click();
  await until(() => marker()?.textContent.includes('"n":1'), 'record reveal in JSON');

  find('button[aria-label="Command Palette"]').click();
  await until(paletteInput, 'open command palette');
  const mostRecent = paletteInput().getAttribute('aria-activedescendant');
  setField(paletteInput(), 'new private tab');
  await until(() => find('#command-new-private-tab[aria-selected="true"]'), 'private tab command');
  key(paletteInput(), 'Enter');
  await until(() => find('.document-title .private-mark') && find('.source-editor .cm-editor'), 'private draft');
  const editor = EditorView.findFromDOM(find('.source-editor .cm-editor'));
  editor.dispatch({ changes: { from: 0, insert: JSON.stringify({ text: privateMarker + '-draft' }) } });
  const paste = new DataTransfer();
  paste.setData('text/plain', JSON.stringify({
    records: [{ status: 200, text: privateMarker + '-paste' }, { status: 503, text: 'example' }],
    padding: 'x'.repeat(1024 * 1024),
  }));
  find('.source-editor .cm-content').dispatchEvent(new ClipboardEvent('paste', { bubbles: true, cancelable: true, clipboardData: paste }));
  await until(() => header() === 'Pasted JSON' && find('.document-title .private-mark') && tree(), 'large private paste');
  key(document.activeElement, 'f', { metaKey: mac, ctrlKey: !mac });
  await until(() => find('.find-bar input'), 'private Find form');
  const privateFind = find('.find-bar');
  setField(privateFind.querySelector('input'), privateMarker + '-paste');
  privateFind.requestSubmit();
  await until(() => find('button[aria-label="Open containing records table"]'), 'private Find match');
  find('button[aria-label="Open containing records table"]').click();
  await until(() => count().includes('2 rows'), 'private Records table');
  const privateFilter = find('form[aria-label="Filter records"]');
  setField(privateFilter.querySelector('[aria-label="Filter field"]'), '/status');
  setField(privateFilter.querySelector('[aria-label="Filter operand"]'), '200');
  privateFilter.requestSubmit();
  await until(() => count().includes('1 row'), 'private Records filter');

  const privateTabId = find('.document-tab.current').dataset.tab;
  find('.tab-label[title="records.json"]').click();
  await until(() => header() === 'records.json', 'normal workspace');
  find('button[aria-label="Command Palette"]').click();
  await until(() => paletteInput()?.getAttribute('aria-activedescendant') === mostRecent, 'private command excluded from palette recents');
  setField(paletteInput(), 'switch tab');
  await until(() => find('#command-switch-tab[aria-selected="true"]'), 'switch tab command');
  key(paletteInput(), 'Enter');
  await until(() => find('#command-tab-' + privateTabId), 'private tab in the switch picker');
  find('#command-tab-' + privateTabId).click();
  await until(() => header() === 'Pasted JSON' && find('.save-status')?.textContent === 'Private · session only', 'private tab active at quit');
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
