<script module lang="ts">
  export type FindOptions = { term: string; scope: 'both' | 'keys' | 'values' | 'source'; caseSensitive: boolean; regex: boolean };
  export type FindTarget = { node: number; scope: number; offset: number; records: number | null };
</script>

<script lang="ts">
  import { onDestroy, tick, untrack } from 'svelte';
  import { invoke } from '@tauri-apps/api/core';
  import { analyze } from './analysis';
  import type { PayloadFormat } from './payload';
  import { pointer, xmlPath, type Node as StructureNode } from './tree';

  type Result = { matches: [number, number][]; targets: (FindTarget | null)[]; partial: boolean; raw: boolean; continuation: number | null };
  type Context = { path: string | null; before: string; matched: string; after: string };
  type Hit = { range: [number, number]; node?: number };
  let { id, format, source, nodes, ready, diskOnly, saved, save, reveal, dismiss }: {
    id: number;
    format: PayloadFormat;
    source?: string;
    nodes: readonly StructureNode[];
    ready: boolean;
    diskOnly: boolean;
    saved?: FindOptions;
    save: (options: FindOptions) => void;
    reveal: (range: [number, number], target?: FindTarget | null) => void;
    dismiss: () => void;
  } = $props();

  const initial = untrack(() => saved);
  let term = $state(initial?.term ?? '');
  let scope = $state<FindOptions['scope']>(initial?.scope ?? 'both');
  let caseSensitive = $state(initial?.caseSensitive ?? false);
  let regex = $state(initial?.regex ?? false);
  let visible = $state(false);
  let input = $state<HTMLInputElement>();
  let form = $state<HTMLFormElement>();
  let matches = $state.raw<Result>();
  let index = $state(-1);
  let pending = $state(false);
  let message = $state('');
  let running: ReturnType<typeof analyze<Result>> | undefined;
  let searched = false;
  let showResults = $state(false);
  let resultsButton = $state<HTMLButtonElement>();
  let list = $state<HTMLDivElement>();
  let scrollTop = $state(0);
  let height = $state(0);
  let cursor = $state(0);
  let context = $state.raw<{ result: Result; first: number; rows: Context[] }>();
  let contextError = $state('');
  const rowHeight = 44;
  const count = $derived(matches?.matches.length ?? 0);
  const first = $derived(Math.max(0, Math.floor(scrollTop / rowHeight) - 2));
  const last = $derived(Math.min(count, Math.ceil((scrollTop + height) / rowHeight) + 2));

  function draftContext(draft: string, hits: Hit[], structure: readonly StructureNode[]) {
    const encoder = new TextEncoder();
    let byte = 0;
    let previous = 0;
    // Skip the low surrogate if a context boundary lands inside an astral character.
    const boundary = (offset: number) => offset + Number((draft.charCodeAt(offset) & 0xfc00) === 0xdc00);
    return hits.map(({ range: [start, end], node }) => {
      const shownEnd = boundary(Math.min(end, start + 128));
      let path = node !== undefined && structure[node]
        ? (format === 'xml' ? xmlPath(structure, node) : pointer(structure, node, true)) : null;
      if (path === null || path.length > 1024) {
        byte += encoder.encode(draft.slice(previous, start)).length;
        previous = start;
        path = byteLabel(byte);
      }
      return { path, before: draft.slice(boundary(Math.max(0, start - 48)), start),
        matched: draft.slice(start, shownEnd), after: end > shownEnd ? '…' : draft.slice(shownEnd, boundary(shownEnd + 48)) };
    });
  }

  function byteLabel(offset: number) { return 'Byte ' + (offset + 1).toLocaleString(); }

  $effect(() => {
    const result = matches;
    if (!visible || !showResults || !result || first >= last) return;
    const offset = first;
    const hits = result.matches.slice(offset, last).map((range, index) => ({ range, node: result.targets[offset + index]?.node }));
    const draft = source;
    const structure = draft === undefined ? [] : nodes;
    let stale = false;
    contextError = '';
    if (draft !== undefined) {
      context = { result, first: offset, rows: draftContext(draft, hits, structure) };
      return;
    }
    const timer = setTimeout(() => {
      void invoke<Context[]>('find_context', { id, hits }).then(rows => {
        if (!stale) context = { result, first: offset, rows };
      }, (error: unknown) => {
        if (!stale) contextError = String(error);
      });
    }, 30);
    return () => { stale = true; clearTimeout(timer); };
  });

  export async function open() {
    if (!visible) {
      visible = true;
      if (term && ready && !matches && !pending) void search();
    }
    await tick();
    input?.focus();
    input?.select();
  }

  function invalidate() {
    running?.cancel();
    running = undefined;
    pending = false;
    matches = undefined;
    index = -1;
    cursor = 0;
    scrollTop = 0;
    if (list) list.scrollTop = 0;
    context = undefined;
    contextError = '';
    message = '';
  }

  export function matchUnavailable() {
    if (!visible || !matches?.matches.length) return 'Run Find to get matches.';
    return undefined;
  }

  export function move(direction: number) {
    if (matchUnavailable() || !matches) return;
    const count = matches.matches.length;
    const next = index < 0 ? (direction > 0 ? 0 : count - 1) : index + direction;
    choose(matches.partial ? Math.max(0, Math.min(next, count - 1)) : (next + count) % count);
  }

  function position(row: number) {
    cursor = row;
    if (!list) return;
    const top = row * rowHeight;
    const bottom = top + rowHeight;
    if (top < list.scrollTop) list.scrollTop = top;
    else if (bottom > list.scrollTop + list.clientHeight) list.scrollTop = bottom - list.clientHeight;
    scrollTop = list.scrollTop;
  }

  function choose(row: number) {
    if (!matches?.matches[row]) return;
    index = row;
    position(row);
    reveal(matches.matches[row], matches.targets?.[row]);
  }

  export async function toggleResults() {
    const opening = !showResults || !visible;
    const restoreFocus = document.activeElement === list;
    if (!visible) {
      showResults = true;
      await open();
    } else showResults = opening;
    await tick();
    if (opening) position(index < 0 ? 0 : index);
    else if (restoreFocus) resultsButton?.focus();
  }

  export function cancelUnavailable() { return pending ? undefined : 'No search is running.'; }

  export function cancel() {
    if (!pending) return;
    invalidate();
    message = 'Search cancelled';
  }

  function close() {
    cancel();
    visible = false;
    showResults = false;
    dismiss();
  }

  async function search(from?: number) {
    if (!visible || !term || !ready) return;
    invalidate();
    const options = { term, scope: diskOnly ? 'source' : scope, caseSensitive, regex: !diskOnly && regex } satisfies FindOptions;
    save(options);
    searched = true;
    pending = true;
    const submittedSource = source;
    const job = analyze<Result>('find_in_document', { id, document: { format, source: submittedSource }, options, from });
    running = job;
    try {
      const result = await job.promise;
      if (running !== job || source !== submittedSource) return;
      if (result) {
        matches = result;
        if (!showResults) move(1);
      } else message = 'Search cancelled';
    } catch (error) {
      if (running === job) message = String(error);
    } finally {
      if (running === job) {
        running = undefined;
        pending = false;
      }
    }
  }

  $effect(() => {
    // Changes to the source invalidate the query before any previous job can reveal a match.
    const draft = source;
    return untrack(() => {
      invalidate();
      if (draft === undefined || !visible || !searched) return;
      const timer = setTimeout(() => void search(), 180);
      return () => clearTimeout(timer);
    });
  });

  $effect(() => {
    if (ready) untrack(() => {
      if (visible && term && !searched && !pending) void search();
    });
  });

  onDestroy(() => {
    running?.cancel();
    running = undefined;
  });

  function keydown(event: KeyboardEvent) {
    if (event.defaultPrevented || event.isComposing || !(event.target instanceof Node)
      || (!form?.contains(event.target) && event.target !== list)) return;
    if (event.key === 'Escape') {
      event.preventDefault();
      close();
    } else if (event.target === list && count) {
      const row = event.key === 'Home' ? 0 : event.key === 'End' ? count - 1
        : event.key === 'ArrowDown' ? cursor + 1 : event.key === 'ArrowUp' ? cursor - 1 : undefined;
      if (row !== undefined) position(Math.max(0, Math.min(count - 1, row)));
      else if (event.key === 'Enter' || event.key === ' ') choose(cursor);
      else return;
      event.preventDefault();
    } else if (event.key === 'Enter' && event.target === input && (matches || event.shiftKey)) {
      event.preventDefault();
      if (matches) move(event.shiftKey ? -1 : 1);
      else void search();
    }
  }
</script>

<svelte:window onkeydown={keydown} />
{#if visible}
  <form bind:this={form} class="analysis-toolbar find-bar" role="search" aria-label="Find in document"
    onsubmit={(event) => { event.preventDefault(); void search(); }}>
    <input bind:this={input} bind:value={term} oninput={invalidate} type="text" aria-label="Find text"
      placeholder="Find in document" autocomplete="off" spellcheck="false" maxlength="512" />
    {#if !diskOnly}<select value={scope} onchange={(event) => { scope = event.currentTarget.value as FindOptions['scope']; invalidate(); }}
      aria-label="Search scope">
      <option value="both">{format === 'xml' ? 'Names and values' : 'Keys and values'}</option>
      <option value="keys">{format === 'xml' ? 'Names' : 'Keys'}</option>
      <option value="values">Values</option><option value="source">Raw source</option>
    </select>{/if}
    <button type="button" aria-label="Match case" title="Match case" aria-pressed={caseSensitive}
      onclick={() => { caseSensitive = !caseSensitive; invalidate(); }}>Aa</button>
    {#if !diskOnly}<button type="button" aria-label="Regular expression" title="Regular expression" aria-pressed={regex}
      onclick={() => { regex = !regex; invalidate(); }}>.*</button>{/if}
    {#if pending}
      <button type="button" onclick={cancel}>Cancel</button>
    {:else}
      <button type="submit" disabled={!ready || !term}>Find</button>
    {/if}
    <button type="button" aria-label="Previous match" title="Previous match (Shift+Enter)" disabled={Boolean(matchUnavailable())} onclick={() => move(-1)}>↑</button>
    <button type="button" aria-label="Next match" title="Next match (Enter)" disabled={Boolean(matchUnavailable())} onclick={() => move(1)}>↓</button>
    <button type="button" bind:this={resultsButton} aria-expanded={showResults}
      aria-controls={showResults ? 'find-results' : undefined} onclick={toggleResults}>Results</button>
    {#if matches?.continuation != null}
      <button type="button" onclick={() => void search(matches?.continuation ?? undefined)}>Find more</button>
    {/if}
    <button type="button" aria-label="Close Find" title="Close Find (Escape)" onclick={close}>×</button>
    <span role="status">
      {#if message}{message}
      {:else if pending}<span class="busy">Searching…</span>
      {:else if matches}
        {#if index >= 0}{index + 1} of {count.toLocaleString()}{:else}{count.toLocaleString()} matches{/if}
        {#if matches.partial} · Partial{/if}{#if matches.raw} · Raw source{/if}
      {/if}
    </span>
  </form>
  {#if showResults}
    <div class="find-results" id="find-results">
      {#if contextError}<p role="alert">{contextError}</p>{/if}
      {#if count}
        <!-- svelte-ignore a11y_no_noninteractive_tabindex (Focus stays on the virtual listbox as options enter and leave the DOM.) -->
        <div class="result-scroll" role="listbox" aria-label="Find results" tabindex="0"
          bind:this={list} bind:clientHeight={height} onscroll={() => { if (list) scrollTop = list.scrollTop; }}
          aria-activedescendant={cursor >= first && cursor < last ? 'find-hit-' + cursor : undefined}>
          <div aria-hidden="true" style:height={first * rowHeight + 'px'}></div>
          {#each matches?.matches.slice(first, last) ?? [] as range, i (first + i)}
            {@const row = first + i}
            {@const detail = context?.result === matches ? context?.rows[row - context.first] : undefined}
            <!-- svelte-ignore a11y_click_events_have_key_events (The listbox handles the keyboard for all options.) -->
            <div role="option" id={'find-hit-' + row} aria-posinset={row + 1} aria-setsize={count} tabindex="-1"
              aria-selected={index === row} class:current={cursor === row} class="find-hit" style:height={rowHeight + 'px'}
              onclick={() => { list?.focus({ preventScroll: true }); choose(row); }}>
              <code class="hit-path" title={detail?.path ?? undefined}>{detail?.path === '' ? '(root)' : detail?.path ?? (source === undefined ? byteLabel(range[0]) : 'Match ' + (row + 1))}</code>
              {#if detail}<code class="hit-snippet"><span class="hit-before"><span>{detail.before}</span></span><mark>{detail.matched || '▏'}</mark><span class="hit-after">{detail.after}</span></code>{/if}
            </div>
          {/each}
          <div aria-hidden="true" style:height={(count - last) * rowHeight + 'px'}></div>
        </div>
      {:else if !pending && !matches}
        <p>Run Find to see results.</p>
      {/if}
    </div>
  {/if}
{/if}

<style>
  .find-results { flex: none; border-bottom: 1px solid var(--line); }
  .find-results p { margin: 0; padding: 6px 12px; color: var(--subtle); font-size: 12px; }
  .result-scroll { overflow: auto; max-height: min(176px, 26vh); }
  .find-hit { box-sizing: border-box; display: grid; align-content: center; padding: 0 12px; gap: 2px; cursor: pointer; }
  .find-hit:hover { background: var(--hover); }
  .find-hit[aria-selected="true"], .result-scroll:focus .current { background: var(--selection); }
  .result-scroll:focus .current { box-shadow: inset 2px 0 var(--accent); }
  .find-hit code { display: block; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font: 12px var(--mono); }
  .hit-path { color: var(--subtle); }
  .find-hit .hit-snippet { display: flex; }
  .hit-before { display: flex; justify-content: flex-end; max-width: 36%; overflow: hidden; }
  .hit-snippet mark, .hit-after { min-width: 0; overflow: hidden; text-overflow: ellipsis; }
  .hit-after { flex: 1; }
  button[aria-expanded="true"] { color: var(--accent); background: var(--selection); }
</style>
