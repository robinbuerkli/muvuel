<script lang="ts" module>
  let nextJob = Date.now() * 1024;
  const pageSize = 40;
  const issueLabels = {
    null: 'Null geometry or coordinates',
    invalid: 'Invalid geometry or coordinates',
    ambiguous: 'Ambiguous members',
    crossing: 'Uncut antimeridian crossing',
    omitted: 'Over the display or processing limit',
    crs: 'Conflicting or unsupported CRS',
  };
</script>

<script lang="ts">
  import { onMount, tick, untrack } from 'svelte';
  import { invoke } from '@tauri-apps/api/core';
  import type { Axis, Crs, MapResult, MapSettings, Mapping, Viewport } from './map/types';
  import type { renderMap } from './map/render';
  import catalogue from '../../crates/core/data/map-crs.json';

  const common = [
    { code: 'wgs84', name: 'WGS 84 geographic (EPSG:4326)', unit: 'degree', group: 'Global' },
    { code: 'epsg3857', name: 'Web Mercator (EPSG:3857)', unit: 'metre', group: 'Global' },
  ] as const;
  const systems = [...common, ...catalogue];
  const groups = [...new Set(systems.map(system => system.group))];
  const systemLabel = (system: (typeof systems)[number]) => typeof system.code === 'number'
    ? `${system.name} (EPSG:${system.code})` : system.name;

  let { id, source, ready, loadError, settings, arrayHint, privateTab, basemap, setBasemap, close, confirm, moved, reveal }: {
    id: number;
    source?: string;
    ready: boolean;
    loadError?: string;
    settings: MapSettings;
    arrayHint: boolean;
    privateTab: boolean;
    basemap?: File;
    setBasemap: (file?: File) => void;
    close: () => void;
    confirm: (mapping: Mapping) => void;
    moved: (viewport: Viewport) => void;
    reveal: (start: number, end: number) => void;
  } = $props();

  let title: HTMLElement;
  let viewport = $state<HTMLElement>();
  let renderer = $state.raw<ReturnType<typeof renderMap>>();
  let result = $state.raw<MapResult>();
  let failure = $state('');
  let renderFailure = $state('');
  let overviewFailure = $state(false);
  let overviewDrawn = $state(false);
  let connected = $state(navigator.onLine);
  let streetDrawn = $state(false);
  let streetFailure = $state(false);
  const online = $derived(connected && !privateTab && !basemap);
  let basemapFailure = $state('');
  let basemapReady = $state(false);
  let basemapDrawn = $state(false);
  let basemapInput = $state<HTMLInputElement>();
  let selected = $state<number>();
  let page = $state(0);
  let configuring = $state(false);
  let mode = $state<'fields' | 'tuple'>('fields');
  let x = $state('');
  let y = $state('');
  let crs = $state<Crs | ''>('');
  let systemSearch = $state('');
  const chosenSystem = $derived(systems.find(system => system.code === crs));
  const outputSystem = $derived(systems.find(system => system.code === result?.crs));
  const filteredSystems = $derived(systems.filter(system =>
    system.code === crs || systemLabel(system).toLowerCase().includes(systemSearch.trim().toLowerCase())));
  const geographicInput = $derived(!chosenSystem || chosenSystem.unit === 'degree');
  let crsInput = $state<HTMLSelectElement>();
  const picked = $derived(result?.features.find(feature => feature.row === selected));
  const isArray = $derived(result?.manual ?? arrayHint);
  const configured = $derived(!isArray || Boolean(settings.mapping));
  const selectableRows = $derived(result?.features.slice(page * pageSize, (page + 1) * pageSize) ?? []);
  const counts = $derived(result?.counts);
  const fieldNames = $derived((result?.fields ?? []).filter(axis => typeof axis === 'string'));

  onMount(() => { title.focus({ preventScroll: true }); });

  $effect(() => {
    if (!ready) return;
    const scope = settings.scope;
    const mapping = settings.mapping;
    const draft = source;
    const job = nextJob += 2;
    let current = true;
    result = undefined;
    failure = '';
    selected = undefined;
    page = 0;
    void invoke<MapResult>('extract_coordinate_map', { id, source: draft, job, scope, mapping }).then(value => {
      if (!current) return;
      result = value;
      if (!mapping && value.manual) {
        suggest(value.fields);
        void tick().then(() => { if (current && document.activeElement === title) crsInput?.focus(); });
      }
    }).catch(error => { if (current) failure = String(error); });
    return () => {
      current = false;
      void invoke('cancel_coordinate_map', { job }).catch(() => {});
    };
  });

  $effect(() => {
    const target = viewport;
    const extracted = result;
    if (!target || !extracted || !configured) return;
    let current = true;
    let instance: ReturnType<typeof renderMap> | undefined;
    const saved = untrack(() => settings.viewport);
    renderFailure = '';
    overviewFailure = false;
    overviewDrawn = false;
    void import('./map/render').then(({ renderMap }) => {
      if (!current) return;
      instance = renderMap(target, extracted.features, saved, select, moved);
      renderer = instance;
      const failedOverview = () => { if (current) overviewFailure = true; };
      void instance.openOverview(() => { if (current) overviewDrawn = true; }, failedOverview).catch(failedOverview);
    }).catch(error => { if (current) renderFailure = String(error); });
    return () => {
      current = false;
      instance?.dispose();
      renderer = undefined;
    };
  });

  $effect(() => {
    const instance = renderer;
    const enabled = online;
    streetDrawn = false;
    streetFailure = false;
    if (!instance || !enabled) return;
    const controller = new AbortController();
    const signal = controller.signal;
    const failed = () => { if (!signal.aborted && !streetDrawn) streetFailure = true; };
    void instance.openStreetMap(signal, () => {
      if (signal.aborted) return;
      streetDrawn = true;
      streetFailure = false;
    }, failed).catch(failed);
    return () => {
      controller.abort();
      instance.removeStreetMap();
    };
  });

  $effect(() => {
    const instance = renderer;
    const archive = basemap;
    basemapFailure = '';
    basemapReady = false;
    basemapDrawn = false;
    if (!instance || !archive) return;
    let current = true;
    void instance.openBasemap(archive, () => {
      if (current) basemapDrawn = true;
    }, () => {
      if (current) basemapFailure = 'Some tiles could not be read from the local basemap.';
    }).then(() => {
      if (current) basemapReady = true;
    }).catch(error => {
      if (current) basemapFailure = String(error);
    });
    return () => { current = false; instance.removeBasemap(); };
  });

  function chooseBasemap(event: Event & { currentTarget: HTMLInputElement }) {
    const file = event.currentTarget.files?.[0];
    if (file) setBasemap(file);
    event.currentTarget.value = '';
  }


  $effect(() => { renderer?.select(selected); });

  function suggest(fields: Axis[]) {
    if (!fields.some(axis => typeof axis === 'string') && fields.some(axis => typeof axis === 'number')) {
      mode = 'tuple';
      return;
    }
    x = String(fields.find(value => typeof value === 'string' && /^(lon|lng|long|longitude|x|e|easting|east|e_lv95)$/i.test(value)) ?? '');
    y = String(fields.find(value => typeof value === 'string' && /^(lat|latitude|y|n|northing|north|n_lv95)$/i.test(value)) ?? '');
  }

  function axis(value: string): Axis | undefined {
    if (mode === 'fields') return value || undefined;
    if (!/^\d+$/.test(value)) return;
    const position = Number(value);
    if (Number.isSafeInteger(position) && position >= 1 && position <= 256) return position - 1;
  }

  const valid = $derived(crs && axis(x) !== undefined && axis(y) !== undefined && axis(x) !== axis(y));

  function apply(event: SubmitEvent) {
    event.preventDefault();
    const first = axis(x);
    const second = axis(y);
    if (!crs || first === undefined || second === undefined || first === second) return;
    configuring = false;
    confirm({ x: first, y: second, crs });
    title.focus({ preventScroll: true });
  }

  export async function editMapping() {
    const mapping = settings.mapping;
    if (mapping) {
      mode = typeof mapping.x === 'number' ? 'tuple' : 'fields';
      x = axisLabel(mapping.x);
      y = axisLabel(mapping.y);
      crs = mapping.crs;
    }
    configuring = true;
    systemSearch = '';
    await tick();
    crsInput?.focus();
  }

  function axisLabel(axis: Axis) { return typeof axis === 'number' ? String(axis + 1) : axis; }

  function select(row: number) {
    selected = row;
    const index = result?.features.findIndex(feature => feature.row === row) ?? -1;
    if (index >= 0) page = Math.floor(index / pageSize);
  }

  export function fitUnavailable() { return renderer && result?.features.length ? undefined : 'No map features are ready.'; }
  export function sourceUnavailable() { return picked ? undefined : 'Select a map feature first.'; }
  export function fit() { renderer?.fit(); }
  export function showSource() { if (picked) reveal(...picked.range); }
</script>

<svelte:window bind:online={connected} />

<section class="map-view" aria-label="Map view">
  <header class="map-header">
    <div class="map-heading">
      <h2 tabindex="-1" bind:this={title}>Coordinate map</h2>
      {#if result?.crs}
        {#if outputSystem}
          <span>{systemLabel(outputSystem)} · {outputSystem.unit === 'degree' ? 'longitude, latitude (°)' : `easting, northing (${outputSystem.unit === 'metre' ? 'm' : outputSystem.unit})`}</span>
        {/if}
        {#if isArray && settings.mapping}
          <span class="mapping-axes">[{axisLabel(settings.mapping.x)} → X, {axisLabel(settings.mapping.y)} → Y]</span>
        {/if}
      {/if}
    </div>
    <div class="map-actions">
      {#if isArray && settings.mapping && !configuring}<button type="button" onclick={editMapping}>Edit mapping</button>{/if}
      {#if renderer}
        <input type="file" accept=".pmtiles" aria-label="Open local basemap" hidden bind:this={basemapInput} onchange={chooseBasemap} />
        <button type="button" class="basemap-action" title="Choose a Protomaps .pmtiles archive" onclick={() => basemapInput?.click()}>Open local basemap</button>
      {/if}
      <button type="button" class="close-map" aria-label="Close map" title="Close map" onclick={close}><span aria-hidden="true">×</span></button>
    </div>
  </header>

  {#if failure || loadError}
    <div class="map-message" role="alert">{failure || loadError}</div>
  {:else if !result}
    <div class="map-message" role="status">{isArray && !configured ? 'Reading coordinate fields…' : 'Preparing map…'}</div>
  {/if}

  {#if isArray && (configuring || (!configured && result))}
    <form class="map-picker" aria-label="Map coordinates" onsubmit={apply}>
      <label>Filter coordinate systems
        <input type="search" bind:value={systemSearch} placeholder="Name or EPSG code" />
      </label>
      <label>Coordinate system
        <select bind:value={crs} bind:this={crsInput} required>
          <option value="">Choose a CRS</option>
          {#each groups as group}
            {@const options = filteredSystems.filter(system => system.group === group)}
            {#if options.length}
              <optgroup label={group}>
                {#each options as system (system.code)}
                  <option value={system.code}>{systemLabel(system)}</option>
                {/each}
              </optgroup>
            {/if}
          {/each}
        </select>
      </label>
      <label>Row layout
        <select bind:value={mode} onchange={() => { x = ''; y = ''; }}>
          <option value="fields">Record fields</option>
          <option value="tuple">Tuple positions</option>
        </select>
      </label>
      <label>{geographicInput ? 'Longitude' : 'Easting'} {mode === 'tuple' ? 'position' : 'field'}
        <input id="map-axis-x" required bind:value={x} list={mode === 'fields' ? 'map-fields' : undefined} inputmode={mode === 'tuple' ? 'numeric' : 'text'}
          placeholder={mode === 'tuple' ? '1-based position' : 'Field name'} />
      </label>
      <label>{geographicInput ? 'Latitude' : 'Northing'} {mode === 'tuple' ? 'position' : 'field'}
        <input id="map-axis-y" required bind:value={y} list={mode === 'fields' ? 'map-fields' : undefined} inputmode={mode === 'tuple' ? 'numeric' : 'text'}
          placeholder={mode === 'tuple' ? '1-based position' : 'Field name'} />
      </label>
      <datalist id="map-fields">
        {#each fieldNames as field}<option value={field}></option>{/each}
      </datalist>
      <button type="submit" disabled={!valid}>Confirm mapping</button>
      {#if settings.mapping}<button type="button" onclick={() => { configuring = false; }}>Cancel</button>{/if}
    </form>
  {/if}

  {#if basemap}
    <div class="basemap-bar" role="status">
      <span title={basemap.name}>{basemap.name}</span>
      {#if basemapFailure}<span>{basemapFailure}</span>
      {:else if !basemapReady}<span>Reading basemap…</span>{/if}
      <button type="button" disabled={!basemapReady} onclick={() => renderer?.fitBasemap()}>Fit basemap coverage</button>
      <button type="button" onclick={() => setBasemap()}>Remove basemap</button>
    </div>
  {/if}

  {#if result && configured}
    <div class="map-content">
      <div class="map-canvas-wrap" data-basemap={basemapDrawn ? 'regional' : streetDrawn ? 'street' : overviewDrawn ? 'world' : undefined}>
        <!-- svelte-ignore a11y_no_noninteractive_tabindex (OpenLayers handles keyboard pan and zoom on its focus target.) -->
        <div class="map-canvas" role="region" aria-label="Map canvas. Use arrow keys to pan and plus or minus to zoom." tabindex="0" bind:this={viewport}></div>
        {#if renderFailure}
          <div class="map-render-error" role="alert">Could not load the map renderer. {renderFailure}</div>
        {:else if !renderer}
          <div class="map-render-error" role="status">Loading map…</div>
        {:else if overviewFailure && !basemapDrawn && !streetDrawn}
          <div class="map-render-error" role="status">Could not load the bundled basemap.</div>
        {/if}
        <div class="map-controls" role="group" aria-label="Map navigation">
          <div class="map-zoom">
            <button type="button" aria-label="Zoom in" title="Zoom in" onclick={() => renderer?.zoom(1)} disabled={!renderer}><span aria-hidden="true">+</span></button>
            <button type="button" aria-label="Zoom out" title="Zoom out" onclick={() => renderer?.zoom(-1)} disabled={!renderer}><span aria-hidden="true">−</span></button>
          </div>
          <button type="button" class="fit-map" aria-label="Fit features" title="Fit features" onclick={fit} disabled={Boolean(fitUnavailable())}><span aria-hidden="true"></span></button>
        </div>
        {#if streetFailure && overviewDrawn}
          <span class="map-basemap-status" role="status">Street map unavailable. Showing offline map.</span>
        {/if}
        <span class="map-credit">
          <a href="https://www.openstreetmap.org/copyright" target="_blank" rel="noreferrer">© OpenStreetMap contributors</a>
          {#if streetDrawn}
            · <a href="https://openfreemap.org/" target="_blank" rel="noreferrer">OpenFreeMap</a>
            · <a href="https://openmaptiles.org/" target="_blank" rel="noreferrer">© OpenMapTiles</a>
          {:else}
            · <a href="https://protomaps.com/" target="_blank" rel="noreferrer">Protomaps</a>
          {/if}
        </span>
      </div>
      <aside class="map-features" aria-label="Map features">
        <div class="feature-summary" role="status">
          <strong>{result.features.length.toLocaleString()} plotted</strong>
          {#if result.message}<span>{result.message}</span>{/if}
          {#if counts?.null}<span>{counts.null.toLocaleString()} null</span>{/if}
          {#if counts?.invalid}<span>{counts.invalid.toLocaleString()} invalid</span>{/if}
          {#if counts?.ambiguous}<span>{counts.ambiguous.toLocaleString()} ambiguous</span>{/if}
          {#if counts?.crossing}<span>{counts.crossing.toLocaleString()} uncut antimeridian crossings</span>{/if}
          {#if counts?.omitted}<span>{counts.omitted.toLocaleString()} omitted</span>{/if}
          {#if result.unscanned}<span>{result.unscanned.toLocaleString()} unscanned</span>{/if}
          {#if counts?.omitted || result.unscanned}<span>Partial display</span>{/if}
        </div>
        {#if result.features.length}
          <div class="feature-action">
            <button type="button" aria-label="Show selected in source" onclick={showSource} disabled={!picked}>Show selected in source<span aria-hidden="true">↗</span></button>
          </div>
          <ol class="feature-list" aria-label="Plotted features">
            {#each selectableRows as feature (feature.row)}
              <li><button type="button" aria-pressed={selected === feature.row} onclick={() => select(feature.row)}>
                <span>{isArray ? 'Row' : 'Feature'} {feature.row + 1}</span>
                <small>{feature.parts.length === 1 ? feature.parts[0].type === 'MultiPoint' ? 'Point' : feature.parts[0].type === 'Polygon' ? 'Area' : 'Line' : feature.parts.length + ' parts'}</small>
              </button></li>
            {/each}
          </ol>
          {#if result.features.length > pageSize}
            <div class="feature-pages">
              <button type="button" aria-label="Previous features" disabled={page === 0} onclick={() => page--}>‹</button>
              <span>{page * pageSize + 1}–{Math.min((page + 1) * pageSize, result.features.length)}</span>
              <button type="button" aria-label="Next features" disabled={(page + 1) * pageSize >= result.features.length} onclick={() => page++}>›</button>
            </div>
          {/if}
        {/if}
        {#if result.issues.length}
          <details class="map-exclusions">
            <summary>Excluded features with source links</summary>
            <ul>
              {#each result.issues as issue (issue.row)}
                <li><button type="button" onclick={() => reveal(...issue.range)}>
                  {isArray ? 'Row' : 'Feature'} {issue.row + 1}<small>{issueLabels[issue.reason]}</small>
                </button></li>
              {/each}
            </ul>
          </details>
        {/if}
      </aside>
    </div>
  {/if}
</section>

<style>
  .map-view { display: flex; min-height: 0; min-width: 0; flex: 1; flex-direction: column; color: var(--text); background: var(--panel); container-type: inline-size; }
  .map-header, .map-picker { display: flex; align-items: center; flex-wrap: wrap; gap: 10px 18px; padding: 10px 14px; border-bottom: 1px solid var(--line); }
  .map-header { justify-content: space-between; gap: 8px 16px; }
  .map-heading { min-width: 0; }
  .map-heading h2 { margin: 0; font-size: 16px; line-height: 1.25; font-weight: 650; }
  .map-heading span, .feature-pages { font: 11px/1.5 var(--mono); color: var(--muted); }
  .map-heading span { overflow-wrap: anywhere; }
  .mapping-axes { padding-inline-start: 0.5em; }
  .map-actions { display: flex; align-items: center; flex-wrap: wrap; gap: 6px; }
  .map-actions .basemap-action { background: var(--source); }
  .map-actions .close-map { display: grid; place-items: center; width: 28px; padding: 0; border-color: transparent; color: var(--subtle); font-size: 22px; line-height: 1; }
  .map-message { margin: 18px; color: var(--muted); }
  .map-picker { align-items: end; background: var(--source); }
  .map-picker label { display: grid; gap: 5px; font-size: 11px; }
  .map-picker input, .map-picker select { max-width: 190px; }
  .basemap-bar { display: flex; gap: 6px 12px; align-items: center; flex-wrap: wrap; padding: 6px 14px; border-bottom: 1px solid var(--line); color: var(--muted); }
  .basemap-bar span { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; max-width: 100%; }
  .map-content { flex: 1; display: grid; grid-template-columns: minmax(0, 1fr) clamp(175px, 23%, 240px); min-height: 0; }
  .map-canvas-wrap { position: relative; min-height: 0; background: #e4eef0; }
  .map-canvas { width: 100%; height: 100%; }
  .map-canvas:focus-visible { outline-offset: -3px; }
  .map-controls { position: absolute; inset: 12px 12px auto auto; display: grid; gap: 7px; }
  .map-zoom, .map-controls .fit-map { background: var(--source); border: 1px solid var(--edge); border-radius: 8px; box-shadow: 0 2px 5px var(--shadow); }
  .map-zoom { display: grid; }
  .map-controls button { display: grid; place-items: center; width: 34px; height: 34px; padding: 0; font-size: 20px; line-height: 1; }
  .map-zoom button { border: 0; border-radius: 0; }
  .map-zoom button:first-child { border-start-start-radius: 7px; border-start-end-radius: 7px; }
  .map-zoom button + button { border-top: 1px solid var(--line); border-end-start-radius: 7px; border-end-end-radius: 7px; }
  .fit-map span { width: 15px; height: 15px; background:
    linear-gradient(currentColor, currentColor) left top / 5px 1.5px,
    linear-gradient(currentColor, currentColor) left top / 1.5px 5px,
    linear-gradient(currentColor, currentColor) right top / 5px 1.5px,
    linear-gradient(currentColor, currentColor) right top / 1.5px 5px,
    linear-gradient(currentColor, currentColor) left bottom / 5px 1.5px,
    linear-gradient(currentColor, currentColor) left bottom / 1.5px 5px,
    linear-gradient(currentColor, currentColor) right bottom / 5px 1.5px,
    linear-gradient(currentColor, currentColor) right bottom / 1.5px 5px; background-repeat: no-repeat; }
  .map-credit { position: absolute; inset: auto 8px 8px auto; max-width: calc(100% - 16px); padding: 3px 7px; border: 1px solid var(--line); border-radius: 5px; color: var(--text); background: var(--source); font-size: 11px; }
  .map-credit a { color: inherit; text-decoration-color: var(--muted); text-underline-offset: 2px; }
  .map-basemap-status { position: absolute; bottom: 34px; right: 8px; padding: 3px 7px; border-radius: 5px; background: var(--source); color: var(--text); font-size: 11px; }
  .map-render-error { position: absolute; inset: 45% 15% auto; padding: 8px; text-align: center; color: #334845; background: #f8fcf9; }
  .map-features { display: flex; flex-direction: column; border-inline-start: 1px solid var(--line); background: var(--source); overflow: auto; }
  .feature-summary { display: grid; gap: 4px; padding: 12px 12px 8px; color: var(--muted); font-size: 11px; }
  .feature-summary strong { color: var(--text); font: 600 12px var(--mono); }
  .feature-action { padding: 0 10px 10px; }
  .feature-action button { display: flex; justify-content: space-between; align-items: baseline; gap: 6px; width: 100%; color: var(--accent); background: var(--selection); font-size: 12px; text-align: start; }
  .feature-action button:disabled { color: var(--muted); background: transparent; }
  .feature-action button:not(:disabled):hover { background: var(--highlight); }
  .feature-list, .map-exclusions ul { list-style: none; margin: 0; padding: 0; }
  .feature-list button, .map-exclusions button { display: flex; align-items: baseline; justify-content: space-between; gap: 6px; width: 100%; border: 0; border-block-start: 1px solid var(--line); border-radius: 0; text-align: start; }
  .feature-list button[aria-pressed='true'] { background: var(--selection); color: var(--accent); box-shadow: inset 2px 0 var(--accent); }
  small { color: var(--muted); }
  .feature-pages { display: flex; align-items: center; justify-content: space-between; padding: 6px 10px; border-top: 1px solid var(--line); }
  .map-exclusions { padding: 8px; border-top: 1px solid var(--line); font-size: 11px; }
  .map-exclusions summary { cursor: pointer; }
  @container (max-width: 475px) {
    .map-content { grid-template-columns: minmax(0, 1fr); grid-template-rows: minmax(0, 1fr) minmax(0, 30%); }
    .map-features { border-inline-start: 0; border-block-start: 1px solid var(--line); }
  }
</style>
