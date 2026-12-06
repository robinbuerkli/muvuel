import { emit } from '@tauri-apps/api/event';

const trials = 20;
const warmups = 3;
const frame = () => new Promise((resolve) => requestAnimationFrame(resolve));
const delay = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
const find = (selector) => document.querySelector(selector);
const open = () => find('button[aria-label="Open file"]');
const tree = () => find('section[aria-label="Read-only structure"] .tree-scroll');
const marker = () => find('section[aria-label="Read-only source"] mark');
const source = () => find('section[aria-label="Read-only source"] pre');
const tabs = () => [...document.querySelectorAll('.document-tab')];
const branch = () => find('nav[aria-label="Current branch"] code')?.textContent;
const inBranch = (name) => branch() === name && tree()?.getAttribute('aria-busy') === 'false';
const sourcePane = () => find('button[aria-label="Source pane"]');
const paletteInput = () => find('dialog[open] input[role="combobox"]');
const mac = /Mac/.test(navigator.platform);

function key(target, key, modifiers = {}) {
  target.dispatchEvent(new KeyboardEvent('keydown', { key, bubbles: true, cancelable: true, ...modifiers }));
}

async function until(predicate, description) {
  const deadline = performance.now() + 15_000;
  while (performance.now() < deadline) {
    await frame();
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
  const wide = Boolean(find('button.node-label[title="features"]'));
  const container = wide ? 'features' : 'records';
  const array = find(`button.node-label[title="${container}"]`);
  if (!array) throw new Error('Choose the USGS fixture or the 100 MiB records fixture.');
  array.click();
  await until(() => inBranch(container), 'the records array');

  const results = [];
  function scroll(viewport, index) {
    const target = index % 2 ? 0 : 384;
    return measure(() => { viewport.scrollTop = target; }, () => viewport.scrollTop === target, 'the scroll position');
  }
  if (wide) results.push(await sample('Scroll within 200 rows', (index) => scroll(tree(), index)));

  results.push(await sample('Open record or return to parent', (index) => {
    const back = index % 2 === 1;
    const button = back ? find('nav[aria-label="Current branch"] button') : find('.large-row button.node-label[title="0"]');
    return measure(() => button.click(), () => inBranch(back ? container : '0'), 'the requested branch');
  }));
  if (wide) {
    if (!inBranch(container)) {
      find('nav[aria-label="Current branch"] button').click();
      await until(() => inBranch(container), 'the parent array');
    }
    results.push(await sample('Change structure page', (index) => {
      const buttons = find('nav[aria-label="Structure pages"]').querySelectorAll('button');
      const back = index % 2 === 1;
      return measure(() => buttons[back ? 0 : 1].click(), () => inBranch(container) &&
        find('.large-row .node-label')?.title === (back ? '0' : '200'), 'the requested record page');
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
    results.push(await sample('Change source page', (index) => {
      const previous = source();
      const buttons = find('nav[aria-label="Source pages"]').querySelectorAll('button');
      return measure(() => buttons[index % 2 ? 0 : 1].click(),
        () => source() && source() !== previous, 'the requested source page');
    }));
  }
  let nextSourceRow = 0;
  async function jump() {
    const previous = marker();
    const rows = tree().querySelectorAll('.row-source');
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

try {
  const report = await benchmark();
  console.table(report.results);
  await emit('navigation-benchmark', report);
} catch (error) {
  await emit('navigation-benchmark', { error: String(error) });
}
