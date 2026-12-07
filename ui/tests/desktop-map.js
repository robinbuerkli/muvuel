import { invoke } from '@tauri-apps/api/core';
import { emit } from '@tauri-apps/api/event';
import { EditorView } from '@codemirror/view';

const find = (selector) => document.querySelector(selector);
const button = (name) => [...document.querySelectorAll('button')].find(item =>
  item.getClientRects().length && (item.getAttribute('aria-label') ?? item.textContent.trim()) === name);
const frame = () => new Promise(resolve => requestAnimationFrame(resolve));
const delay = (ms) => new Promise(resolve => setTimeout(resolve, ms));
const features = () => [...document.querySelectorAll('.feature-list button')];
const canvas = () => find('.map-canvas canvas');
const readyMap = () => canvas()?.width && !find('.map-render-error');
const worldMap = () => readyMap() && find('[data-basemap="world"]');
const mapVisible = () => Boolean(find('[aria-label="Map view"]'));
const status = () => find('.feature-summary')?.textContent ?? '';
const mapTab = () => find('.document-tab.current .tab-label');
const out = [];
const violations = [];
function simulateNetwork(connected) {
  Object.defineProperty(navigator, 'onLine', { configurable: true, value: connected });
  window.dispatchEvent(new Event(connected ? 'online' : 'offline'));
}
document.addEventListener('securitypolicyviolation', event => violations.push(event.blockedURI));
new PerformanceObserver(list => {
  for (const { name } of list.getEntries()) {
    const url = new URL(name);
    if (['http:', 'https:'].includes(url.protocol) &&
      !['ipc.localhost', 'tauri.localhost', 'localhost'].includes(url.hostname)) out.push(name);
  }
}).observe({ type: 'resource', buffered: true });

async function wait(check, description) {
  const until = performance.now() + 34_000;
  while (performance.now() < until) {
    if (check()) return;
    await delay(4);
  }
  throw new Error('Timed out waiting for ' + description);
}

function key(target, value) {
  target.dispatchEvent(new KeyboardEvent('keydown', { key: value, code: value, bubbles: true, cancelable: true }));
}

function field(input, value) {
  input.value = value;
  input.dispatchEvent(new Event(input instanceof HTMLSelectElement ? 'change' : 'input', { bubbles: true }));
}

function dropText(name, text) {
  const payload = new DataTransfer();
  payload.items.add(new File([text], name));
  window.dispatchEvent(new DragEvent('drop', { dataTransfer: payload }));
}

async function command(label, id) {
  button('Command Palette').click();
  const search = () => find('dialog[open] input');
  await wait(search, 'the command palette');
  field(search(), label);
  await wait(() => find('#command-' + id + '[aria-selected="true"]'), label);
  key(search(), 'Enter');
}

async function selectMapping(crs = 'epsg3857') {
  const picker = () => find('form[aria-label="Map coordinates"]');
  await wait(picker, 'the mapping picker');
  if (canvas() || !button('Confirm mapping').disabled) throw new Error('Coordinates were approved implicitly.');
  if (crs === '2056') {
    field(picker().querySelector('input[type=search]'), 'LV95');
    await wait(() => {
      const systems = [...picker().querySelector('select').options].filter(option => option.value);
      return systems.length === 1 && systems[0].value === '2056';
    }, 'searchable Swiss LV95 CRS');
  }
  field(picker().querySelector('select'), crs);
  field(find('#map-axis-x'), '1');
  field(find('#map-axis-y'), '2');
  await wait(() => !button('Confirm mapping').disabled, 'explicit mapping confirmation');
  picker().requestSubmit();
  await wait(() => status().includes('2 plotted') && readyMap(), 'projected coordinates');
}

async function smoke(restore) {
  await wait(() => button('Open file') && !button('Open file').disabled, 'the workbench');
  if (restore) {
    await wait(() => worldMap() && status().includes('2 plotted'), 'restored map and confirmed mapping');
    const session = await invoke('load_session');
    const tab = session.tabs.find(tab => tab.id === session.activeId);
    const [longitude, latitude] = tab.map.viewport ?? [];
    if (!tab.map.open || tab.map.mapping.crs !== 2056 ||
      !(longitude > 7 && longitude < 9 && latitude > 46 && latitude < 49) ||
      session.tabs.some(tab => tab.title === 'private-coordinates.json')) {
      throw new Error('The mapping, viewport or private tab policy did not survive restart.');
    }
    return;
  }

  dropText('orders.json', '[{"id":12,"price":9},{"id":13,"price":11}]');
  await wait(() => mapTab()?.title === 'orders.json' && find('.document-status')?.textContent.includes('Valid'), 'ordinary JSON');
  if (button('Map')) throw new Error('Map was offered for an ordinary records array.');
  button('Command Palette').click();
  await wait(() => find('dialog[open] input'), 'palette on ordinary JSON');
  const palette = find('dialog[open] input');
  field(palette, 'Open Map');
  await frame();
  if (find('#command-open-map') || find('#command-map-coordinates')) throw new Error('The palette exposed unavailable map actions.');
  find('dialog[open] .palette-head button').click();
  await wait(() => !find('dialog[open]'), 'palette closed');
  button('Open file').click();
  await wait(() => button('Map'), 'GeoJSON eligibility');
  await command('open map', 'open-map');
  await wait(() => worldMap() && status().includes('2 plotted') && status().includes('1 null'), 'offline GeoJSON and bundled world map');
  const credit = find('.map-credit a');
  if (credit?.href !== 'https://www.openstreetmap.org/copyright' || !credit.textContent.includes('OpenStreetMap contributors')) {
    throw new Error('The bundled basemap is missing OpenStreetMap attribution.');
  }
  const mapView = find('.map-view');
  mapView.style.width = '420px';
  await frame();
  const mapBox = find('.map-canvas-wrap').getBoundingClientRect();
  const listBox = find('.map-features').getBoundingClientRect();
  const controlsBox = find('.map-controls').getBoundingClientRect();
  const creditBox = find('.map-credit').getBoundingClientRect();
  if (listBox.y < mapBox.bottom || controlsBox.right > mapBox.right || creditBox.bottom > mapBox.bottom) {
    throw new Error('Map controls or attribution overflowed the compact layout.');
  }
  mapView.style.width = '';
  await frame();
  await command('fit map to features', 'fit-map');
  const map = find('.map-canvas .ol-viewport');
  const box = map.getBoundingClientRect();
  // The fitted dateline points land near the horizontal padding.
  for (const x of [32, box.width - 32, 38, box.width - 38]) {
    if (features().some(item => item.ariaPressed === 'true')) break;
    map.dispatchEvent(new PointerEvent('pointerdown', { pointerId: 1, clientX: box.left + x, clientY: box.top + box.height / 2, bubbles: true, button: 0, isPrimary: true }));
    map.dispatchEvent(new PointerEvent('pointerup', { pointerId: 1, clientX: box.left + x, clientY: box.top + box.height / 2, bubbles: true, button: 0, isPrimary: true }));
    await delay(260);
  }
  await wait(() => features().some(item => item.ariaPressed === 'true'), 'map hit testing');
  features()[1].focus();
  features()[1].click();
  await command('show selected feature in source', 'map-feature-source');
  const mark = () => find('.large-source mark')?.textContent;
  await wait(() => !mapVisible() && mark()?.includes('[-179,10,4]'), 'source jump with original elevation');

  dropText('route.geojson', '{"type":"MultiLineString","coordinates":[[[8.52,47.37],[8.55,47.38]],[[8.56,47.39],[8.6,47.4]]]}');
  await wait(() => mapTab()?.title === 'route.geojson' && button('Map'), 'GeoJSON route eligibility');
  button('Map').click();
  await wait(() => worldMap() && status().includes('1 plotted'), 'plotted GeoJSON polyline');

  dropText('polar.geojson', '{"type":"Point","coordinates":[35,89]}');
  await wait(() => mapTab()?.title === 'polar.geojson' && button('Map'), 'polar GeoJSON');
  button('Map').click();
  await wait(() => readyMap() && find('[data-projection="EPSG:4326"]') && status().includes('1 plotted'), 'polar fallback');

  const tuples = '[[2683941.5303,1247167.3930],[2600000,1200000],["8",0]]';
  dropText('tuples.json', '{"positions":' + tuples + '}');
  await wait(() => mapTab()?.title === 'tuples.json' && find('#node-1 .node-label')?.textContent === 'positions', 'nested tuple array');
  find('#node-1').click();
  await wait(() => button('Map'), 'tuple map eligibility');
  await command('map coordinates', 'map-coordinates');
  await selectMapping('2056');
  if (!find('.map-heading')?.textContent.includes('Swiss LV95')) throw new Error('Swiss LV95 was not the chosen CRS.');
  features()[0].focus();
  features()[0].click();
  await wait(() => !button('Show selected in source').disabled, 'editable feature selection');
  button('Show selected in source').click();
  await wait(() => {
    const editor = find('.cm-editor');
    if (!editor || mapVisible()) return false;
    const state = EditorView.findFromDOM(editor).state;
    const { from, to } = state.selection.main;
    return state.sliceDoc(from, to).includes('1247167.3930');
  }, 'editable source selection');
  const editor = EditorView.findFromDOM(find('.cm-editor'));
  editor.dispatch({ changes: { from: 1, insert: '"title":"Zürich",' } });
  await wait(() => find('#node-2 .node-label')?.textContent === 'positions', 'reparsed map scope after an edit');
  find('#node-2').click();
  await wait(() => button('Map'), 'retained map eligibility after an edit');
  button('Map').click();
  await wait(readyMap, 'reopened confirmed map after its node ID changed');
  button('Zoom in').click();
  if (typeof __MUVUEL_MAP_ARCHIVE__ !== 'undefined') {
    const input = find('input[accept=".pmtiles"]');
    const archive = new File([Uint8Array.from(atob(__MUVUEL_MAP_ARCHIVE__), char => char.charCodeAt(0))], 'zurich.pmtiles');
    const data = new DataTransfer();
    data.items.add(archive);
    input.files = data.files;
    input.dispatchEvent(new Event('change', { bubbles: true }));
    await wait(() => {
      const bar = find('.basemap-bar');
      const fit = button('Fit basemap coverage');
      if (bar && fit?.disabled && !bar.textContent.includes('Reading basemap')) throw new Error(bar.textContent.trim());
      return fit && !fit.disabled;
    }, 'local PMTiles archive');
    button('Fit basemap coverage').click();
    await wait(() => {
      if (find('.basemap-bar')?.textContent.includes('could not be read')) throw new Error('Could not draw local basemap tiles.');
      return find('[data-basemap="regional"]');
    }, 'local street tiles rendered');
    button('Remove basemap').click();
    await wait(() => !find('.basemap-bar') && worldMap(), 'restored bundled basemap');
  }
  await wait(() => find('.save-status')?.textContent === 'Saved locally', 'saved viewport');
  const normal = mapTab();

  await command('new private tab', 'new-private-tab');
  dropText('private-coordinates.json', '[[951781.6462824891,6002677.9975327142],[0,0],["8",0]]');
  await wait(() => mapTab()?.title === 'private-coordinates.json' && button('Map'), 'private coordinates');
  await command('map coordinates', 'map-coordinates');
  await selectMapping();
  normal.click();
  await wait(readyMap, 'normal map after selecting its tab');
  await wait(() => find('.save-status')?.textContent === 'Saved locally', 'saved active map');
}

async function streetSmoke() {
  await wait(() => button('Open file') && !button('Open file').disabled, 'the workbench');
  button('Open file').click();
  await wait(() => button('Map'), 'street map fixture');
  button('Map').click();
  await wait(() => find('[data-basemap="street"] [data-projection="EPSG:3857"]') && status().includes('1 plotted'), 'Positron tiles and overlay in Web Mercator');
  if (!out.some(url => url.startsWith('https://tiles.openfreemap.org/planet/') && url.endsWith('.pbf')) ||
      !find('.map-credit')?.textContent.includes('OpenFreeMap') || !find('.map-credit')?.textContent.includes('OpenMapTiles')) {
    throw new Error('The visible street map is missing tiles or attribution.');
  }
  if (button('Go offline') || button('Street map')) throw new Error('The manual basemap toggle is still visible.');
  simulateNetwork(false);
  await wait(worldMap, 'bundled overview after going offline');
  simulateNetwork(true);
  await wait(() => find('[data-basemap="street"]'), 'Positron after returning to street mode');
  await command('new private tab', 'new-private-tab');
  await wait(() => !mapVisible(), 'the private scratch tab');
  await delay(250);
  const privateRequests = out.length;
  dropText('private-point.geojson', '{"type":"Point","coordinates":[2.3522,48.8566]}');
  await wait(() => mapTab()?.title === 'private-point.geojson' && button('Map'), 'private GeoJSON');
  button('Map').click();
  await wait(worldMap, 'offline basemap in a private tab');
  await delay(250);
  if (out.length !== privateRequests) {
    throw new Error('Private tabs must stay offline.');
  }
  if (violations.length) throw new Error(JSON.stringify({ violations }));
}

async function benchmark() {
  await wait(() => button('Open file') && !button('Open file').disabled, 'the workbench');
  const original = mapTab();
  const records = JSON.stringify(Array.from({ length: 140 }, (_, id) => ({ id, state: 'ready' })));
  dropText('navigation.json', records);
  await wait(() => mapTab()?.title === 'navigation.json' && find('.tree-scroll [role=treeitem]'), 'the loaded navigation tab');
  const navigation = mapTab();
  button('Open file').click();
  await wait(() => button('Map') && mapTab() !== navigation, 'indexed benchmark fixture');
  const fixture = mapTab();
  const results = {};
  const p95 = values => Number(values.sort((a, b) => a - b)[Math.ceil(values.length * 0.95) - 1].toFixed(1));
  async function measure(start, ready, paint = true) {
    const began = performance.now();
    start();
    if (paint) {
      while (!ready() && performance.now() - began < 34_000) await frame();
      if (!ready()) throw new Error('A benchmark action did not complete.');
      await frame();
    } else await wait(ready, 'benchmark action');
    return performance.now() - began;
  }
  async function sample(name, test) {
    const values = [];
    for (let trial = 0; trial < 23; trial++) {
      const value = await test(trial).catch(error => {
        throw new Error(`${name}, trial ${trial + 1}: ${error.message}`, { cause: error });
      });
      if (trial >= 3) values.push(value);
    }
    results[name] = p95(values);
  }
  function sourceJump(trial = 0) {
    const row = find(`#node-${1 + (trial % 2) * 3}`);
    if (!row) throw new Error('Navigation tab has no available rows.');
    return measure(() => row.click(), () => {
      const editor = find('.cm-editor');
      if (!editor || row.getAttribute('aria-selected') !== 'true') return false;
      const state = EditorView.findFromDOM(editor).state;
      const { from, to } = state.selection.main;
      return to > from && state.sliceDoc(from, to).includes(`"id":${trial % 2}`);
    });
  }
  await sample('idle tab switch', async () => {
    fixture.click();
    await frame();
    return measure(() => navigation.click(), () => mapTab() === navigation && Boolean(find('.cm-editor')));
  });
  await sample('idle structure to source', sourceJump);
  fixture.click();
  await wait(() => button('Map'), 'map action');
  await emit('navigation-benchmark-ready', true);
  await emit('map-benchmark-phase', 'baseline');
  await delay(800);
  await emit('map-benchmark-phase', 'first map');
  const firstMapMs = await measure(() => button('Map').click(), worldMap);
  await emit('map-benchmark-phase', 'map idle');
  await delay(800);
  await emit('map-benchmark-phase', 'interactions');
  const during = [];
  const thumbnail = document.createElement('canvas');
  thumbnail.width = 42;
  thumbnail.height = 26;
  const thumbnailContext = thumbnail.getContext('2d', { willReadFrequently: true });
  function rendered() {
    thumbnailContext.clearRect(0, 0, 42, 26);
    for (const canvas of document.querySelectorAll('.map-canvas canvas')) thumbnailContext.drawImage(canvas, 0, 0, 42, 26);
    return thumbnailContext.getImageData(0, 0, 42, 26).data.join(',');
  }
  async function mapInteraction(action) {
    const before = rendered();
    return measure(action, () => rendered() !== before);
  }
  await sample('map zoom', trial => mapInteraction(() => button(trial % 2 ? 'Zoom out' : 'Zoom in').click()));
  await sample('map pan', async trial => {
    const target = find('.map-canvas');
    target.focus();
    const elapsed = await mapInteraction(() => key(target, trial % 2 ? 'ArrowRight' : 'ArrowLeft'));
    await delay(100);
    return elapsed;
  });
  await sample('feature selection', (trial) => {
    const item = features()[trial % features().length];
    return measure(() => item.click(), () => item.ariaPressed === 'true');
  });
  await sample('selection to source', async () => {
    const item = features()[0];
    item.click();
    await wait(() => !button('Show selected in source').disabled, 'selected feature');
    const elapsed = await measure(() => button('Show selected in source').click(), () => !mapVisible() && Boolean(find('.large-source mark')));
    button('Map').click();
    await wait(readyMap, 'reopened map');
    return elapsed;
  });
  button('Close map').click();
  await wait(() => !mapVisible(), 'closed map');
  await emit('map-benchmark-phase', 'released');
  await delay(800);
  await emit('map-benchmark-phase', 'contention');
  async function beginMapEntry() {
    fixture.click();
    await wait(() => button('Map'), 'map benchmark tab');
    if (mapVisible()) {
      button('Close map').click();
      await wait(() => !mapVisible(), 'reset map view');
    }
    button('Map').click();
    await wait(() => mapVisible(), 'in-flight map');
  }
  await sample('tab switch during map entry', async (trial) => {
    await beginMapEntry();
    const elapsed = await measure(() => navigation.click(), () => mapTab() === navigation && Boolean(find('.cm-editor')));
    during.push(await sourceJump(trial));
    return elapsed;
  });
  results['structure to source after map switch'] = p95(during.slice(3));
  if (mapVisible() || canvas()) throw new Error('The previous map survived the tab switch.');
  await sample('palette during map entry', async () => {
    await beginMapEntry();
    const search = () => find('dialog[open] input');
    const opened = await measure(() => button('Command Palette').click(), search);
    const filtered = await measure(() => field(search(), 'map'), () => search()?.value === 'map' && find('#command-open-map'));
    find('dialog[open] .palette-head button').click();
    await wait(() => !search(), 'closed benchmark palette');
    navigation.click();
    return Math.max(opened, filtered);
  });
  const competing = JSON.stringify(Array.from({ length: 75_000 }, (_, id) => ({ id, value: 'competing import' })));
  await sample('tab switch during map entry and import', async trial => {
    await beginMapEntry();
    const id = 1000 + trial;
    const importJob = invoke('paste_large', { id, title: 'competing.json', privateTab: true, source: competing });
    const elapsed = await measure(() => navigation.click(), () => mapTab() === navigation && Boolean(find('.cm-editor')));
    await importJob;
    await invoke('close_large', { id });
    return elapsed;
  });
  await wait(() => find('.save-status')?.textContent === 'Saved locally', 'saved benchmark file reference');
  const workspace = await invoke('load_session');
  const fileTab = workspace.tabs.find(tab => tab.title === fixture.title);
  const sampledAt = performance.now();
  const payload = await invoke('extract_coordinate_map', { id: fileTab.id, scope: 0, job: Date.now() * 1024 + 1_000_000 });
  const bridgeMs = Number((performance.now() - sampledAt).toFixed(1));
  const bridgeBytes = new TextEncoder().encode(JSON.stringify(payload)).byteLength;
  original.click();
  return { fixture: fixture.title, webview: navigator.userAgent, firstMapMs: Number(firstMapMs.toFixed(1)),
    trials: 20, p95Ms: results, bridgeMs, bridgeBytes };
}

try {
  const mode = new URL(import.meta.url).search.slice(1);
  if (mode === 'benchmark') {
    const result = await benchmark();
    await emit('navigation-benchmark', { ...result, externalRequests: out, blockedRequests: violations });
  } else if (mode === 'street') {
    await streetSmoke();
    await emit('desktop-smoke', true);
  } else {
    await smoke(mode === 'restore');
    if (out.length || violations.length) throw new Error(JSON.stringify({ out, violations }));
    await emit('desktop-smoke', true);
  }
} catch (error) {
  const event = new URL(import.meta.url).search.slice(1) === 'benchmark' ? 'navigation-benchmark' : 'desktop-smoke';
  await emit(event, { error: String(error), stack: error instanceof Error ? error.stack : undefined });
}
