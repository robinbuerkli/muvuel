<script module lang="ts">
  const operators = {
    contains: 'Contains text', equals: 'Equals JSON', greater: 'Greater than', greaterEqual: 'At least',
    less: 'Less than', lessEqual: 'At most', exists: 'Exists', missing: 'Is missing', null: 'Is null',
  } as const;
  type Operator = keyof typeof operators;
  type Condition = { field: string[]; op: Operator; operand: string };
  type Sort = { field: string[]; descending: boolean };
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

  type Span = [number, number];
  type RecordPage = {
    total: number; offset: number; ambiguous: number; partial: boolean; columns: string[][]; fields: string[][];
    rows: { index: number; span: Span; cells: { text: string; kind: string; span?: Span }[] }[];
  };
  let { id, privateTab, source, ready, settings, save, reveal, areaHeight }: {
    id: number; privateTab?: boolean; source?: string; ready: boolean; settings?: TableState; areaHeight: number;
    save: (table: TableState) => void; reveal: (start: number, end: number) => void;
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
  let queryJob: ReturnType<typeof analyze<RecordPage>> | undefined;
  let queued: ReturnType<typeof setTimeout> | undefined;
  let transferJob: { cancel: () => void } | undefined;

  let filterInput = $state<HTMLInputElement>();
  let sortInput = $state<HTMLInputElement>();
  let field = $state('');
  let op = $state<Operator>('equals');
  let operand = $state('');
  let sortPath = $state('');
  let descending = $state(false);
  let presetName = $state('');
  const takesOperand = $derived(!(['exists', 'missing', 'null'] as Operator[]).includes(op));

  function release() {
    clearTimeout(queued);
    queued = undefined;
    queryJob?.cancel();
    queryJob = undefined;
    transferJob?.cancel();
    transferJob = undefined;
    transfer = '';
    pending = false;
    rows.reset();
    result = undefined;
    if (token !== undefined) void invoke('release_table', { id, token }).catch(() => {});
    token = undefined;
  }

  $effect(() => {
    const input = source;
    const query = settings?.open && ready ? $state.snapshot(settings.query) : undefined;
    if (query && input === undefined) {
      untrack(() => void run(query, input));
    } else {
      untrack(release);
      if (query) {
        pending = true;
        queued = setTimeout(() => void run(query, input), 120);
      }
    }
  });
  onDestroy(release);

  async function run(query: TableQuery, input: string | undefined) {
    release();
    message = '';
    pending = true;
    const job = analyze<RecordPage>('query_records', { id, source: input, query });
    queryJob = job;
    try {
      const page = await job.promise;
      if (queryJob !== job || source !== input) return;
      if (page) {
        result = page;
        fields = page.fields;
        token = job.job;
        rows.reset(page.offset, page.rows, page.total);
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

  function submitFilter(event: SubmitEvent) {
    event.preventDefault();
    const path = parseField(field);
    if (!settings || !path?.length) { message = 'Enter a field name or a JSON Pointer such as /properties/status.'; return; }
    change({ filters: [...settings.query.filters, { field: path, op, operand: takesOperand ? operand : '' }] });
    operand = '';
  }

  function submitSort(event: SubmitEvent) {
    event.preventDefault();
    const path = parseField(sortPath);
    if (!path?.length) { message = 'Enter the field to sort.'; return; }
    change({ sort: { field: path, descending } });
  }

  function sortColumn(path: string[]) {
    const current = settings?.query.sort;
    change({ sort: { field: path, descending: current && pointer(current.field) === pointer(path) ? !current.descending : false } });
  }

  function showColumn() {
    const path = parseField(sortPath);
    if (!path?.length || !result) { message = 'Enter the field to display.'; return; }
    const columns = result.columns.filter((column) => pointer(column) !== pointer(path));
    change({ columns: [...columns.slice(0, 7), path] });
  }

  function savePreset(event: SubmitEvent) {
    event.preventDefault();
    const name = presetName.trim();
    if (!settings || !name) return;
    const named = settings.named.filter((preset) => preset.name !== name);
    save({ ...settings, named: [...named.slice(-19), { name, query: settings.query }] });
    presetName = '';
  }

  function usePreset(name: string) {
    const preset = settings?.named.find((preset) => preset.name === name);
    if (preset) change({ filters: preset.query.filters, any: preset.query.any, sort: preset.query.sort, columns: preset.query.columns });
  }

  export function unavailable() { return settings?.open ? undefined : 'Open a records table first.'; }
  export function exportUnavailable() {
    return unavailable() ?? (pending || transfer || token === undefined ? 'Wait for a completed query.'
      : result?.partial ? 'Copy and export require a complete result.' : undefined);
  }
  export async function focusFilter() { await tick(); filterInput?.focus(); }
  export async function focusSort() { await tick(); sortInput?.focus(); }
  export function resetFilters() { change({ filters: [], any: false }); }

  export async function send(mode: 'copy' | 'export') {
    if (exportUnavailable()) return;
    transfer = mode === 'copy' ? 'Copying…' : 'Exporting…';
    message = '';
    const job = analyze<string | null>(mode === 'copy' ? 'copy_records' : 'export_records', { id, token });
    transferJob = job;
    try {
      const data = await job.promise;
      if (transferJob !== job) return;
      if (typeof data === 'string') {
        await navigator.clipboard.writeText(data);
        if (transferJob === job) message = 'Copied matching rows';
      } else if (data === undefined) message = 'Cancelled';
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
      release();
      message = 'Table query cancelled';
    }
    queryJob?.cancel();
    transferJob?.cancel();
  }
</script>

{#if settings?.open}
  {@const { query } = settings}
  <!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions (The separator is a focusable window splitter.) -->
  <div class="records-divider" role="separator" tabindex="0" aria-label="Resize records table"
    aria-orientation="horizontal" aria-controls="records-panel" aria-valuemin={minHeight} aria-valuemax={maxHeight} aria-valuenow={height}
    title="Drag or use the arrow keys to resize" style:height={dividerHeight + 'px'}
    onpointerdown={startResize} onpointermove={moveResize} onpointerup={endResize}
    onpointercancel={endResize} onlostpointercapture={endResize} onkeydown={resizeWithKey}></div>
  <section id="records-panel" class="records-panel" aria-label="Records table" style:height={height + 'px'}>
    <div class="analysis-toolbar records-head">
      <h2>Records</h2>
      <span role="status">
        {#if pending}<span class="busy">Running query…</span>
        {:else if transfer}<span class="busy">{transfer}</span>
        {:else if message}{message}
        {:else if result}
          {result.total.toLocaleString()} {result.total === 1 ? 'row' : 'rows'}
          {#if result.partial} · Partial, first 300,000 matches{/if}
          {#if result.ambiguous} · {result.ambiguous.toLocaleString()} ambiguous rows skipped in comparisons{/if}
        {:else if !ready}<span class="busy">Waiting for document…</span>
        {/if}
      </span>
      <button type="button" title={exportUnavailable()} disabled={Boolean(exportUnavailable())} onclick={() => send('copy')}>Copy matching rows</button>
      <button type="button" title={exportUnavailable()} disabled={Boolean(exportUnavailable())} onclick={() => send('export')}>Export…</button>
      {#if pending || transfer}<button type="button" onclick={cancel}>Cancel job</button>{/if}
      <button type="button" aria-label="Close records table" onclick={() => settings && save({ ...settings, open: false })}>×</button>
    </div>
    <datalist id="record-fields">
      {#each fields as path (pointer(path))}<option value={pointer(path)}></option>{/each}
    </datalist>
    <div class="record-controls">
      <form class="analysis-toolbar" aria-label="Filter records" onsubmit={submitFilter}>
        <input bind:this={filterInput} bind:value={field} list="record-fields" aria-label="Filter field" placeholder="Field or /path" maxlength="512" required />
        <select bind:value={op} aria-label="Filter operation">
          {#each Object.entries(operators) as [value, text]}<option {value}>{text}</option>{/each}
        </select>
        {#if takesOperand}
          <input bind:value={operand} aria-label="Filter operand" placeholder={op === 'contains' ? 'Text' : 'JSON value'} maxlength="1024" required={op !== 'contains'} />
        {/if}
        <button type="submit" disabled={query.filters.length >= 16}>Add filter</button>
        {#if query.filters.length}
          <select value={query.any ? 'any' : 'all'} aria-label="Match conditions"
            onchange={(event) => change({ any: event.currentTarget.value === 'any' })}>
            <option value="all">Match all</option><option value="any">Match any</option>
          </select>
          <button type="button" onclick={resetFilters}>Reset filters</button>
        {/if}
      </form>
      <form class="analysis-toolbar" aria-label="Sort records" onsubmit={submitSort}>
        <input bind:this={sortInput} bind:value={sortPath} list="record-fields" aria-label="Column path" placeholder="Column or /path" maxlength="512" required />
        <select bind:value={descending} aria-label="Sort direction">
          <option value={false}>Ascending</option><option value={true}>Descending</option>
        </select>
        <button type="submit">Sort by</button>
        <button type="button" onclick={showColumn} disabled={!result}>Show column</button>
        {#if query.sort}<button type="button" onclick={() => change({ sort: undefined })}>Clear sort</button>{/if}
      </form>
      {#if query.filters.length}
        <div class="analysis-toolbar active-filters" aria-label="Active filters">
          {#each query.filters as condition, index}
            <button type="button" title="Remove this filter" onclick={() => change({ filters: query.filters.filter((_, i) => i !== index) })}>
              <code>{pointer(condition.field)}</code> {operators[condition.op]} {condition.operand} ×
            </button>
          {/each}
        </div>
      {/if}
      <form class="analysis-toolbar" aria-label="Saved filters" onsubmit={savePreset}>
        <input bind:value={presetName} aria-label="Filter set name" placeholder="Filter set name" maxlength="48" required />
        <button type="submit" disabled={!query.filters.length}>Save filters</button>
        {#if settings.named.length}
          <select aria-label="Apply saved filters" onchange={(event) => { usePreset(event.currentTarget.value); event.currentTarget.value = ''; }}>
            <option value="">Saved filters</option>
            {#each settings.named as preset (preset.name)}<option value={preset.name}>{preset.name}</option>{/each}
          </select>
        {/if}
      </form>
    </div>
    {#if result}
      <!-- svelte-ignore a11y_no_noninteractive_tabindex (Keyboard users need to scroll the Records viewport.) -->
      <div class="records-scroll virtual-scroll" role="region" aria-label="Matching records viewport" tabindex="0"
        bind:this={viewport} bind:clientHeight={viewportHeight} onscroll={refreshRows}>
        <table aria-label="Matching records" aria-rowcount={result.total + 1} style:min-width={80 + result.columns.length * 160 + 'px'}>
          <thead><tr aria-rowindex="1"><th scope="col">Index</th>
            {#each result.columns as column (pointer(column))}
              {@const sort = query.sort && pointer(query.sort.field) === pointer(column) ? query.sort : undefined}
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
              <tr aria-rowindex={rows.first + i + 2}><th scope="row"><button type="button" aria-label={'Show record ' + row.index} onclick={() => reveal(...row.span)}>{row.index}</button></th>
                {#each row.cells as cell}
                  <td>
                    {#if cell.span}
                      {@const span = cell.span}
                      <button type="button" class={'node-value ' + cell.kind} title={cell.text} onclick={() => reveal(...span)}>{cell.text}</button>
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
    {#if !pending && !result && ready}
      <button class="rerun-records" type="button" onclick={() => void run(query, source)}>Run query</button>
    {/if}
  </section>
{/if}
