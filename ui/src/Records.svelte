<script module lang="ts">
  const operators = {
    contains: 'Contains text', equals: 'Equals JSON', greater: 'Greater than', greaterEqual: 'At least',
    less: 'Less than', lessEqual: 'At most', exists: 'Exists', missing: 'Is missing', null: 'Is null',
  } as const;
  type Operator = keyof typeof operators;
  type Condition = { field: string[]; op: Operator; operand: string };
  type Sort = { field: string[]; descending: boolean; numeric?: boolean };
  export type TableQuery = { scope: number; path?: string[]; filters: Condition[]; any: boolean; columns: string[][]; sort?: Sort };
  export type TableState = { open: boolean; query: TableQuery; named: { name: string; query: TableQuery }[] };

  export function parseField(path: string): string[] | undefined {
    if (!path) return [];
    if (!path.startsWith('/')) return [path];
    if (/~(?![01])/u.test(path)) return;
    return path.slice(1).split('/').map((part) => part.replaceAll('~1', '/').replaceAll('~0', '~'));
  }

  function pointer(field: string[]) {
    return '/' + field.map((part) => part.replaceAll('~', '~0').replaceAll('/', '~1')).join('/');
  }
</script>

<script lang="ts">
  import { onDestroy, tick, untrack } from 'svelte';
  import { invoke } from '@tauri-apps/api/core';
  import { analyze } from './analysis';
  import { RowWindow } from './row-window.svelte';
  import type { PayloadFormat } from './payload';
  import { draftBreadcrumbs, type Breadcrumb, type Node as StructureNode } from './tree';
  import type { Command } from './commands';

  type Span = [number, number];
  type RecordPage = {
    total: number; offset: number; ambiguous: number; partial: boolean; columns: string[][]; fields: string[][];
    rows: { index: number; span: Span; cells: { text: string; kind: string; span?: Span }[] }[];
  };
  let { id, format, privateTab, source, structure, ready, settings, save, reveal, areaHeight, resume, remember }: {
    id: number; format: PayloadFormat; privateTab?: boolean; source?: string; ready: boolean; settings?: TableState; areaHeight: number;
    structure: readonly StructureNode[];
    save: (table: TableState) => void; reveal: (start: number, end: number) => void;
    resume: (key: string) => number | undefined;
    remember: (id: number, key: string, row: number) => void;
  } = $props();

  const heightKey = 'muvuel.recordsHeight';
  const dividerHeight = 10;
  let fraction = $state(readHeight());
  let drag: { id: number; y: number; height: number } | undefined;
  const available = $derived(Math.max(0, areaHeight - dividerHeight));
  const minHeight = $derived(Math.min(140, Math.round(available * 0.35)));
  const maxHeight = $derived(Math.max(Math.round(available * 0.65), available - 120));
  const height = $derived(Math.min(maxHeight, Math.max(minHeight, Math.round(available * fraction))));

  function readHeight() {
    try {
      const stored = Number(localStorage.getItem(heightKey));
      if (stored > 0 && stored < 1) return stored;
    } catch { /* The default applies when storage is unavailable. */ }
    return 0.44;
  }

  function resize(next: number) {
    if (available) fraction = Math.min(maxHeight, Math.max(minHeight, next)) / available;
  }

  function rememberHeight() {
    if (privateTab) return;
    try { localStorage.setItem(heightKey, String(fraction)); }
    catch { /* The resized panel still applies in this tab. */ }
  }

  function startResize(event: PointerEvent & { currentTarget: HTMLDivElement }) {
    if (drag || event.button !== 0) return;
    event.currentTarget.setPointerCapture(event.pointerId);
    drag = { id: event.pointerId, y: event.clientY, height };
  }

  function moveResize(event: PointerEvent) {
    if (drag?.id === event.pointerId) resize(drag.height + drag.y - event.clientY);
  }

  function endResize(event: PointerEvent) {
    if (drag?.id !== event.pointerId) return;
    drag = undefined;
    rememberHeight();
  }

  function resizeWithKey(event: KeyboardEvent) {
    switch (event.key) {
      case 'ArrowUp': resize(height + 24); break;
      case 'ArrowDown': resize(height - 24); break;
      case 'Home': resize(minHeight); break;
      case 'End': resize(maxHeight); break;
      default: return;
    }
    event.preventDefault();
    rememberHeight();
  }

  let result = $state.raw<RecordPage>();
  let fields = $state.raw<string[][]>([]);
  let token = $state<number>();
  let pending = $state(false);
  const rows = new RowWindow<RecordPage['rows'][number]>(50, 34);
  let viewport = $state<HTMLDivElement>();
  let viewportHeight = $state(0);
  let transfer = $state('');
  let message = $state('');
  let applied = $state('');
  let appliedSort = $state.raw<Sort>();
  let queryJob: ReturnType<typeof analyze<RecordPage>> | undefined;
  let queued: ReturnType<typeof setTimeout> | undefined;
  let transferJob: { cancel: () => void } | undefined;

  const panels = ['Filters', 'Sort', 'Columns', 'Views', 'Export'] as const;
  type Panel = typeof panels[number];
  let panel = $state<Panel>();
  let popover = $state<HTMLDivElement>();
  let toolbar = $state<HTMLDivElement>();
  let trigger: HTMLButtonElement | undefined;
  let panelMessage = $state('');
  let location = $state.raw<{ start: number; end: number; key: string; input: string | undefined }>();
  let marked = $state.raw<{ row: number; start: number; end: number }>();
  let locationMessage = $state('');
  let editing = $state<number>();
  let field = $state('');
  let op = $state<Operator>('equals');
  let operand = $state('');
  let sortPath = $state('');
  let descending = $state(false);
  let numeric = $state(false);
  let columnPath = $state('');
  let presetName = $state('');
  const takesOperand = $derived(!(['exists', 'missing', 'null'] as Operator[]).includes(op));
  const scope = $derived(settings?.open && ready ? settings.query.scope : undefined);
  const queryKey = $derived(scope === undefined ? '' : JSON.stringify(settings?.query));
  let crumbs = $state.raw<Breadcrumb[]>([]);
  const scopePath = $derived.by(() => {
    if (scope === undefined) return '';
    const draftPath = source !== undefined && format === 'json' ? settings?.query.path : undefined;
    if (draftPath) return draftPath.length ? pointer(draftPath) : '(root)';
    const items = source === undefined ? crumbs : structure[scope] ? draftBreadcrumbs(structure, scope, format) : [];
    if (!items.length) return '';
    const segments = items.slice(1).map((item) => item.label);
    if (format === 'xml' && segments.length) segments[segments.length - 1] = segments[segments.length - 1].replace(/\[\d+\]$/u, '');
    return segments.length ? '/' + segments.join('/') : format === 'xml' ? '/' : '(root)';
  });

  $effect(() => {
    const node = scope;
    if (source !== undefined || node === undefined) return;
    crumbs = [];
    let current = true;
    void invoke<Breadcrumb[]>('large_breadcrumbs', { id, node }).then(items => {
      if (current) crumbs = items;
    }).catch(() => {});
    return () => { current = false; };
  });

  function releaseToken(old: number | undefined) {
    if (old !== undefined) void invoke('release_table', { id, token: old }).catch(() => {});
  }

  function stopJobs() {
    clearTimeout(queued);
    queued = undefined;
    queryJob?.cancel();
    queryJob = undefined;
    transferJob?.cancel();
    transferJob = undefined;
    transfer = '';
    pending = false;
  }

  function release() {
    stopJobs();
    rows.reset();
    result = undefined;
    fields = [];
    applied = '';
    appliedSort = undefined;
    releaseToken(token);
    token = undefined;
  }

  let previousTarget: { input: string | undefined; scope: number } | undefined;
  $effect(() => {
    const input = source;
    const key = queryKey;
    const node = scope;
    untrack(() => {
      if (!key || node === undefined || previousTarget?.input !== input || previousTarget?.scope !== node) {
        release();
        if (previousTarget?.scope !== node || !key) dismiss(false);
      } else stopJobs();
      marked = undefined;
      locationMessage = '';
      previousTarget = node === undefined ? undefined : { input, scope: node };
      message = '';
      if (key === applied || !key) return;
      if (input === undefined) void run(key, input);
      else {
        pending = true;
        queued = setTimeout(() => void run(key, input), 120);
      }
    });
  });
  onDestroy(release);

  async function run(key: string, input: string | undefined) {
    queued = undefined;
    message = '';
    pending = true;
    const query: TableQuery = JSON.parse(key);
    const job = analyze<RecordPage>('query_records', { id, document: { format, source: input }, query, previous: token });
    queryJob = job;
    try {
      const page = await job.promise;
      if (queryJob !== job || source !== input || queryKey !== key) {
        if (page) releaseToken(job.job);
        return;
      }
      if (page) {
        releaseToken(token);
        result = page;
        fields = page.fields;
        token = job.job;
        applied = key;
        appliedSort = query.sort;
        const restored = resume(key) ?? 0;
        rows.reset(page.offset, page.rows, page.total);
        await tick();
        if (viewport && token === job.job) {
          rows.seek(viewport, Math.min(restored, Math.max(0, page.total - 1)), page.total);
          refreshRows();
        }
      } else {
        message = 'Table query cancelled';
      }
    } catch (error) {
      if (queryJob === job) message = String(error);
    } finally {
      if (queryJob === job) {
        queryJob = undefined;
        pending = false;
      }
    }
  }

  function refreshRows() {
    if (token === undefined || !result || !viewport) return;
    const current = token;
    rows.update(viewport, result.total, async (offset) =>
      (await invoke<RecordPage>('record_page', { id, token: current, offset })).rows,
      (error) => { message = String(error); });
  }

  export function showLocation(start: number, end: number) {
    if (format === 'json') location = { start, end, key: queryKey, input: source };
  }

  export function focus() { (viewport ?? toolbar?.querySelector<HTMLElement>('button'))?.focus(); }

  $effect(() => {
    const request = location;
    const page = result;
    const current = token;
    if (!request || !viewport || !page || current === undefined || queryKey !== applied
      || request.key !== applied || source !== request.input) return;
    let live = true;
    locationMessage = '';
    void invoke<'outside' | 'filtered' | 'partial' | { row: number }>('locate_record',
      { id, token: current, position: request.start }).then((match) => {
      if (!live || !viewport || location !== request) return;
      if (typeof match === 'object') {
        marked = { row: match.row, start: request.start, end: request.end };
        rows.seek(viewport, match.row, page.total);
        refreshRows();
      } else {
        marked = undefined;
        locationMessage = match === 'filtered' ? 'Selected record is filtered out'
          : match === 'partial' ? 'Selected record is unavailable in this partial result'
          : 'Selection is outside the current records';
      }
    }).catch(() => { if (live) locationMessage = 'Could not locate the selected record'; });
    return () => { live = false; };
  });

  function selectRecord(span: Span, offset: number) {
    location = undefined;
    locationMessage = '';
    marked = { row: offset, start: span[0], end: span[1] };
    reveal(...span);
  }

  function selectedCell(row: RecordPage['rows'][number], offset: number) {
    if (marked?.row !== offset || row.span[0] === marked.start) return;
    const { start, end } = marked;
    return row.cells.find(cell => cell.span?.[0] === start && cell.span[1] === end)
      ?? row.cells.find(cell => cell.span && cell.span[0] <= start && start < cell.span[1]);
  }

  $effect(() => {
    if (viewport && viewportHeight > 0 && result && token !== undefined) untrack(refreshRows);
  });

  function goToRecord(event: SubmitEvent) {
    event.preventDefault();
    const row = Number(new FormData(event.currentTarget as HTMLFormElement).get('row'));
    if (viewport && result && row > 0) {
      rows.seek(viewport, row - 1, result.total);
      refreshRows();
    }
  }

  function change(partial: Partial<TableQuery>) {
    if (settings) save({ ...settings, query: { ...settings.query, ...partial } });
  }

  function describe(condition: Condition) {
    const operation = format === 'xml' && condition.op === 'equals' ? 'Equals text' : operators[condition.op];
    return [pointer(condition.field), operation, condition.operand].filter(Boolean).join(' ');
  }

  function dismiss(restore = true) {
    if (!panel) return;
    panel = undefined;
    if (restore) trigger?.focus();
    trigger = undefined;
  }

  async function openPanel(next: Panel, button?: HTMLButtonElement, index?: number) {
    if (!settings?.open) return;
    trigger = button ?? toolbar?.querySelector<HTMLButtonElement>(`button[data-panel="${next}"]`) ?? undefined;
    panelMessage = '';
    editing = index;
    const condition = index === undefined ? undefined : settings.query.filters[index];
    field = condition ? pointer(condition.field) : '';
    op = condition?.op ?? 'equals';
    operand = condition?.operand ?? '';
    const sort = settings.query.sort;
    sortPath = sort ? pointer(sort.field) : '';
    descending = sort?.descending ?? false;
    numeric = sort?.numeric ?? false;
    columnPath = '';
    panel = next;
    await tick();
    if (panel !== next) return;
    popover?.querySelector<HTMLElement>('input:not(:disabled), button:not(:disabled)')?.focus();
    if (!popover?.contains(document.activeElement)) popover?.focus();
  }

  function dismissOnPointer(event: PointerEvent) {
    if (!panel || !(event.target instanceof Node) || toolbar?.contains(event.target) || popover?.contains(event.target)) return;
    const previous = trigger;
    const focused = document.activeElement;
    dismiss(false);
    requestAnimationFrame(() => {
      if (!panel && (document.activeElement === document.body || document.activeElement === focused)) previous?.focus();
    });
  }

  function dismissOnKey(event: KeyboardEvent) {
    if (event.key !== 'Escape' || !panel || event.defaultPrevented || event.isComposing) return;
    if (!popover?.contains(document.activeElement) && !toolbar?.contains(document.activeElement)) return;
    event.preventDefault();
    dismiss();
  }

  function focusToolbar(next: Panel) {
    dismiss(false);
    toolbar?.querySelector<HTMLButtonElement>(`button[data-panel="${next}"]`)?.focus();
  }

  function submitFilter(event: SubmitEvent) {
    event.preventDefault();
    const path = parseField(field);
    if (!settings || !path?.length) { panelMessage = format === 'xml' ? 'Enter an XML field such as @status.' : 'Enter a field name or a JSON Pointer such as /properties/status.'; return; }
    const filters = [...settings.query.filters];
    filters[editing ?? filters.length] = { field: path, op, operand: takesOperand ? operand : '' };
    change({ filters });
    dismiss();
  }

  function submitSort(event: SubmitEvent) {
    event.preventDefault();
    const path = parseField(sortPath);
    if (!path?.length) { panelMessage = 'Enter the field to sort.'; return; }
    change({ sort: { field: path, descending, numeric: format === 'xml' && numeric } });
    dismiss();
  }

  function sortColumn(path: string[]) {
    const current = settings?.query.sort;
    const sameColumn = current && pointer(current.field) === pointer(path);
    change({ sort: { field: path, descending: sameColumn ? !current.descending : false, numeric: sameColumn ? current.numeric : undefined } });
  }

  function showColumn(event: SubmitEvent) {
    event.preventDefault();
    const path = parseField(columnPath);
    if (!path?.length || !result) { panelMessage = 'Enter the field to display.'; return; }
    const columns = settings?.query.columns.length ? settings.query.columns : result.columns;
    if (columns.some((column) => pointer(column) === pointer(path))) { panelMessage = 'This column is already shown.'; return; }
    if (columns.length >= 8) { panelMessage = 'Hide a column before adding another.'; return; }
    change({ columns: [...columns, path] });
    dismiss();
  }

  function savePreset(event: SubmitEvent) {
    event.preventDefault();
    const name = presetName.trim();
    if (!settings || !name) return;
    const named = settings.named.filter((preset) => preset.name !== name);
    save({ ...settings, named: [...named.slice(-19), { name, query: settings.query }] });
    presetName = '';
    dismiss();
  }

  function usePreset(name: string) {
    const preset = settings?.named.find((preset) => preset.name === name);
    if (preset) change({ filters: preset.query.filters, any: preset.query.any, sort: preset.query.sort, columns: preset.query.columns });
    dismiss();
  }

  export function unavailable() { return settings?.open ? undefined : 'Open a records table first.'; }
  export function exportUnavailable() {
    return unavailable() ?? (pending || transfer || token === undefined || queryKey !== applied ? 'Wait for a completed query.'
      : result?.partial ? 'Copy and export require a complete result.' : undefined);
  }
  export function focusFilter() { return openPanel('Filters'); }
  export function focusSort() { return openPanel('Sort'); }
  export function resetFilters() { change({ filters: [], any: false }); dismiss(); }
  export function viewCommands(): Command[] {
    return settings?.named.map(({ name }, index) => ({ id: `records-view-${index}`, label: name, run: () => usePreset(name) })) ?? [];
  }

  export async function send(mode: 'copy' | 'export', format?: 'csv' | 'xlsx') {
    if (exportUnavailable()) return;
    transfer = mode === 'copy' ? 'Copying…' : 'Exporting…';
    message = '';
    const job = analyze<string | boolean>(mode === 'copy' ? 'copy_records' : 'export_records', { id, token, format });
    transferJob = job;
    try {
      const data = await job.promise;
      if (transferJob !== job) return;
      if (typeof data === 'string') {
        await navigator.clipboard.writeText(data);
        if (transferJob === job) message = 'Copied matching rows';
      } else message = data ? 'Exported matching rows' : 'Cancelled';
    } catch (error) {
      if (transferJob === job) message = String(error);
    } finally {
      if (transferJob === job) {
        transferJob = undefined;
        transfer = '';
      }
    }
  }

  function cancel() {
    if (queued !== undefined) {
      stopJobs();
      message = 'Table query cancelled';
    }
    queryJob?.cancel();
    transferJob?.cancel();
  }
</script>

<svelte:window onpointerdown={dismissOnPointer} onkeydown={dismissOnKey} />

{#if settings?.open}
  {@const { query } = settings}
  <!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions (The separator is a focusable window splitter.) -->
  <div class="records-divider" role="separator" tabindex="0" aria-label="Resize records table"
    aria-orientation="horizontal" aria-controls="records-panel" aria-valuemin={minHeight} aria-valuemax={maxHeight} aria-valuenow={height}
    title="Drag or use the arrow keys to resize" style:height={dividerHeight + 'px'}
    onpointerdown={startResize} onpointermove={moveResize} onpointerup={endResize}
    onpointercancel={endResize} onlostpointercapture={endResize} onkeydown={resizeWithKey}></div>
  <section id="records-panel" class="records-panel" aria-label="Records table" style:height={height + 'px'}>
    <div class="analysis-toolbar records-head" role="group" aria-label="Records toolbar" bind:this={toolbar}>
      <h2>Records</h2>
      {#if scopePath}<code class="records-path" title={scopePath}>{scopePath}</code>{/if}
      <span role="status">
        {#if result}
          <span>{result.total.toLocaleString()} {result.total === 1 ? 'row' : 'rows'}{result.partial ? ' · Partial' : ''}</span>
        {/if}
        <span class="records-status-detail" title={message || locationMessage || (result?.ambiguous ? `${result.ambiguous.toLocaleString()} ambiguous rows skipped in comparisons` : undefined)}>
          {#if pending}<span class="busy">{result ? '· Updating…' : 'Running query…'}</span>
          {:else if transfer}<span class="busy">· {transfer}</span>
          {:else if message}· {message}
          {:else if locationMessage}· {locationMessage}
          {:else if result && queryKey !== applied}· Previous result
          {:else if result?.ambiguous}· {result.ambiguous.toLocaleString()} skipped
          {:else if !ready}<span class="busy">Waiting for document…</span>
          {/if}
        </span>
      </span>
      <div class="records-query-summary">
        {#each query.filters as condition, index}
          <button type="button" class="record-condition" title={describe(condition)}
            aria-label={'Edit filter ' + describe(condition)}
            aria-expanded={panel === 'Filters' && editing === index} aria-controls={panel === 'Filters' ? 'records-options' : undefined}
            onclick={(event) => panel === 'Filters' && editing === index ? dismiss() : openPanel('Filters', event.currentTarget, index)}>
            {describe(condition)}
          </button>
        {/each}
        {#if query.sort}
          {@const label = pointer(query.sort.field) + (query.sort.descending ? ' ↓' : ' ↑') + (query.sort.numeric ? ' · Numeric' : '')}
          <button type="button" class="record-condition" title={label} aria-label={'Edit sort ' + label}
            aria-expanded={panel === 'Sort'} aria-controls={panel === 'Sort' ? 'records-options' : undefined}
            onclick={(event) => panel === 'Sort' ? dismiss() : openPanel('Sort', event.currentTarget)}>{label}</button>
        {/if}
      </div>
      {#each panels as option}
        <button type="button" data-panel={option} aria-expanded={panel === option}
          aria-controls={panel === option ? 'records-options' : undefined}
          onclick={(event) => panel === option && trigger === event.currentTarget ? dismiss() : openPanel(option, event.currentTarget)}>{option}</button>
      {/each}
      {#if pending || transfer}<button type="button" onclick={cancel}>Cancel job</button>{/if}
      <button type="button" aria-label="Close records table" onclick={() => settings && save({ ...settings, open: false })}>×</button>
    </div>
    {#if panel}
      <div id="records-options" class="records-options" role="group" aria-label={panel + ' options'} tabindex="-1" bind:this={popover}>
        {#if panel === 'Filters'}
          <form class="analysis-toolbar" aria-label="Filter records" onsubmit={submitFilter}>
            <input bind:value={field} list="record-fields" aria-label="Filter field" placeholder="Field or /path" maxlength="512" required />
            <select bind:value={op} aria-label="Filter operation">
              {#each Object.entries(operators) as [value, text]}{#if format !== 'xml' || value !== 'null'}<option {value}>{format === 'xml' && value === 'equals' ? 'Equals text' : text}</option>{/if}{/each}
            </select>
            {#if takesOperand}
              <input bind:value={operand} aria-label="Filter operand" placeholder={op === 'contains' || (format === 'xml' && op === 'equals') ? 'Text' : format === 'xml' ? 'Number' : 'JSON value'} maxlength="1024" required={op !== 'contains'} />
            {/if}
            <button type="submit" disabled={editing === undefined && query.filters.length >= 16}>{editing === undefined ? 'Add filter' : 'Apply filter'}</button>
            {#if editing !== undefined}
              <button type="button" onclick={() => {
                change({ filters: query.filters.filter((_, index) => index !== editing) });
                focusToolbar('Filters');
              }}>Remove filter</button>
            {:else if query.filters.length}
              <select value={query.any ? 'any' : 'all'} aria-label="Match conditions"
                onchange={(event) => change({ any: event.currentTarget.value === 'any' })}>
                <option value="all">Match all</option><option value="any">Match any</option>
              </select>
              <button type="button" onclick={resetFilters}>Reset filters</button>
            {/if}
          </form>
        {:else if panel === 'Sort'}
          <form class="analysis-toolbar" aria-label="Sort records" onsubmit={submitSort}>
            <input bind:value={sortPath} list="record-fields" aria-label="Sort field" placeholder="Field or /path" maxlength="512" required />
            <select bind:value={descending} aria-label="Sort direction">
              <option value={false}>Ascending</option><option value={true}>Descending</option>
            </select>
            {#if format === 'xml'}
              <label><input type="checkbox" bind:checked={numeric} /> Numeric sort</label>
            {/if}
            <button type="submit">Sort by</button>
            {#if query.sort}<button type="button" onclick={() => { change({ sort: undefined }); focusToolbar('Sort'); }}>Clear sort</button>{/if}
          </form>
        {:else if panel === 'Columns'}
          {@const columns = query.columns.length ? query.columns : result?.columns ?? []}
          <form class="analysis-toolbar" aria-label="Add records column" onsubmit={showColumn}>
            <input bind:value={columnPath} list="record-fields" aria-label="Column path" placeholder="Field or /path" maxlength="512" required />
            <button type="submit" disabled={!result}>Show column</button>
            {#if query.columns.length}<button type="button" onclick={() => { change({ columns: [] }); dismiss(); }}>Reset columns</button>{/if}
          </form>
          {#if columns.length > 1}
            <div class="analysis-toolbar" role="group" aria-label="Visible columns">
              {#each columns as column (pointer(column))}
                <button type="button" aria-label={'Hide column ' + pointer(column)}
                  onclick={() => { change({ columns: columns.filter(path => path !== column) }); dismiss(); }}>
                  {pointer(column)} ×
                </button>
              {/each}
            </div>
          {/if}
        {:else if panel === 'Views'}
          {#if settings.named.length}
            <div class="analysis-toolbar" role="group" aria-label="Saved views">
              {#each settings.named as preset (preset.name)}
                <button type="button" onclick={() => usePreset(preset.name)}>{preset.name}</button>
              {/each}
            </div>
          {/if}
          <form class="analysis-toolbar" aria-label="Save view" onsubmit={savePreset}>
            <input bind:value={presetName} aria-label="View name" placeholder="View name" maxlength="48" required />
            <button type="submit">Save view</button>
          </form>
        {:else}
          <div class="analysis-toolbar">
            <button type="button" disabled={Boolean(exportUnavailable())} onclick={() => { dismiss(); void send('copy'); }}>Copy matching rows</button>
            <button type="button" disabled={Boolean(exportUnavailable())} onclick={() => { dismiss(); void send('export'); }}>Export {format.toUpperCase()}…</button>
            <button type="button" disabled={Boolean(exportUnavailable())} onclick={() => { dismiss(); void send('export', 'csv'); }}>Export CSV…</button>
            <button type="button" disabled={Boolean(exportUnavailable())} onclick={() => { dismiss(); void send('export', 'xlsx'); }}>Export XLSX…</button>
          </div>
          {#if exportUnavailable()}<p>{exportUnavailable()}</p>{/if}
        {/if}
        {#if panelMessage}<p role="status">{panelMessage}</p>{/if}
      </div>
    {/if}
    <datalist id="record-fields">
      {#each fields as path (pointer(path))}<option value={pointer(path)}></option>{/each}
    </datalist>
    {#if result}
      <!-- svelte-ignore a11y_no_noninteractive_tabindex (Keyboard users need to scroll the Records viewport.) -->
      <div class="records-scroll virtual-scroll" role="region" aria-label="Matching records viewport" tabindex="0"
        bind:this={viewport} bind:clientHeight={viewportHeight}
        onscroll={() => { refreshRows(); if (applied) remember(id, applied, rows.top); }}>
        <table aria-label="Matching records" aria-rowcount={result.total + 1}>
          <thead><tr aria-rowindex="1"><th scope="col">Index</th>
            {#each result.columns as column (pointer(column))}
              {@const sort = appliedSort && pointer(appliedSort.field) === pointer(column) ? appliedSort : undefined}
              <th scope="col" aria-sort={sort ? (sort.descending ? 'descending' : 'ascending') : undefined}>
                <button type="button" title={'Sort by ' + pointer(column)} onclick={() => sortColumn(column)}>
                  {pointer(column)}{sort ? (sort.descending ? ' ↓' : ' ↑') : ''}
                </button>
              </th>
            {/each}
          </tr></thead>
          <tbody>
            <tr aria-hidden="true" class="record-space"><td colspan={result.columns.length + 1} style:height={rows.before + 'px'}></td></tr>
            {#each rows.rows as row, i (rows.first + i)}
              {#if row}
              {@const offset = rows.first + i}
              {@const currentCell = selectedCell(row, offset)}
              <tr aria-rowindex={offset + 2} class:record-selected={marked?.row === offset}><th scope="row"><button type="button" aria-label={'Show record ' + row.index} aria-current={marked?.row === offset && !currentCell ? 'true' : undefined} onclick={() => selectRecord(row.span, offset)}>{row.index}</button></th>
                {#each row.cells as cell}
                  <td>
                    {#if cell.span}
                      {@const span = cell.span}
                      <button type="button" class={'node-value ' + cell.kind} title={cell.text} aria-current={currentCell === cell ? 'true' : undefined} onclick={() => selectRecord(span, offset)}>{cell.text}</button>
                    {:else}
                      <span class="missing-cell">{cell.text}</span>
                    {/if}
                  </td>
                {/each}
              </tr>
              {:else}<tr aria-hidden="true"><td colspan={result.columns.length + 1}></td></tr>{/if}
            {/each}
            <tr aria-hidden="true" class="record-space"><td colspan={result.columns.length + 1} style:height={rows.after + 'px'}></td></tr>
          </tbody>
        </table>
      </div>
      {#if result.total > 0}
        <form class="analysis-toolbar record-pages" aria-label="Record navigation" onsubmit={goToRecord}>
          <input type="number" name="row" min="1" max={result.total} placeholder="Row" aria-label="Go to record row" required />
          <button type="submit">Go</button>
        </form>
      {/if}
    {/if}
    {#if !pending && queryKey && applied !== queryKey}
      <button class="rerun-records" type="button" onclick={() => void run(queryKey, source)}>Run query</button>
    {/if}
  </section>
{/if}
