<script lang="ts">
  import { onMount } from 'svelte';
  import { invoke } from '@tauri-apps/api/core';
  import type { Command } from './commands';
  import type { FindTarget } from './Find.svelte';

  type Row = { id: number; label: string; kind: string; preview: string; children: number; start: number; end: number; duplicate: boolean };
  type Page = { scope: Row; parent: number | null; parentOffset: number; offset: number; rows: Row[] };
  type Diagnostic = { message: string; offset: number };
  type Source = { text: string; start: number; end: number; anchor: number; highlight_end: number | null; tokens: [number, number, string][] };

  let { id, bytes, view, scope, offset, position, end, match, ready, browse, locate, jump, records }: {
    id: number;
    bytes: number;
    view: 'source' | 'split' | 'tree';
    scope: number;
    offset: number;
    position: number;
    end?: number;
    match?: FindTarget;
    ready: (id: number) => Promise<void>;
    browse: (scope: number, offset: number) => void;
    locate: (position: number) => void;
    jump: (start: number, end: number, node?: number) => void;
    records: (scope: number) => void;
  } = $props();

  let loaded = $state(false);
  let failure = $state('');
  let result = $state.raw<Page | { diagnostic: Diagnostic }>();
  let source = $state.raw<Source>();
  let sourcePosition = $state<number>();
  let treeError = $state('');
  let sourceError = $state('');
  let paging = $state(false);
  let marker = $state<HTMLElement>();
  let jumpStart = $state<HTMLElement>();
  let structure = $state<HTMLDivElement>();
  let rowInput = $state<HTMLInputElement>();
  const page = $derived(result && 'rows' in result ? result : undefined);
  const diagnostic = $derived(result && 'diagnostic' in result ? result.diagnostic : undefined);
  const markEnd = $derived(source ? (source.highlight_end && source.highlight_end > source.anchor
    ? source.highlight_end : Math.min(source.text.length, source.anchor + ((source.text.codePointAt(source.anchor) ?? 0) > 0xffff ? 2 : 1))) : 0);
  const showSource = $derived(view !== 'tree');
  const showStructure = $derived(view !== 'source');
  const recordTarget = $derived(match?.records ?? (page?.scope.kind === 'array' ? scope : undefined));
  const sourceUnavailable = () => showSource && source && sourcePosition === position && !sourceError ? undefined : 'Open the JSON pane and wait for its page.';
  const branchUnavailable = () => showStructure && page && !paging && !treeError ? undefined : 'Open Structure and wait for its page.';
  const previousSourceUnavailable = () => sourceUnavailable() ?? (source?.start === 0 ? 'Already at the first JSON page.' : undefined);
  const nextSourceUnavailable = () => sourceUnavailable() ?? (source && source.end >= bytes ? 'Already at the last JSON page.' : undefined);
  const previousBranchUnavailable = () => branchUnavailable() ?? (page?.offset === 0 ? 'Already at the first structure page.' : undefined);
  const nextBranchUnavailable = () => branchUnavailable() ?? (page && page.offset + page.rows.length >= page.scope.children ? 'Already at the last structure page.' : undefined);
  const parentUnavailable = () => branchUnavailable() ?? (page?.parent == null ? 'This branch has no parent.' : undefined);

  function previousSource() { if (!previousSourceUnavailable() && source) locate(Math.max(0, source.start - 8192)); }
  function nextSource() { if (!nextSourceUnavailable() && source) locate(source.end); }
  function previousBranch() { if (!previousBranchUnavailable() && page) browse(scope, Math.max(0, page.offset - page.rows.length)); }
  function nextBranch() { if (!nextBranchUnavailable() && page) browse(scope, page.offset + page.rows.length); }
  function goToParent() { if (!parentUnavailable() && page?.parent != null) browse(page.parent, page.parentOffset); }
  function scrollToJump() {
    if (marker?.classList.contains('range')) jumpStart?.scrollIntoView({ block: 'center' });
    else marker?.scrollIntoView({ block: 'nearest' });
  }

  function showRow(row: Row) {
    if (sourcePosition === row.start && position === row.start && end === row.end) scrollToJump();
    jump(row.start, row.end, row.id);
  }

  function isShown(row: Row) { return showSource && position === row.start && end === row.end; }
  function showBranch() { if (!branchUnavailable() && page) showRow(page.scope); }
  function showDiagnostic() { if (diagnostic) jump(diagnostic.offset, diagnostic.offset); }

  function sourcePieces(page: Source, start: number, end: number) {
    const pieces: { text: string; kind?: string }[] = [];
    let cursor = start;
    for (const [from, to, kind] of page.tokens) {
      if (from >= end || cursor >= end) break;
      if (to <= cursor) continue;
      if (cursor < from) pieces.push({ text: page.text.slice(cursor, from) });
      pieces.push({ text: page.text.slice(Math.max(cursor, from), Math.min(to, end)), kind });
      cursor = to;
    }
    if (cursor < end) pieces.push({ text: page.text.slice(cursor, end) });
    return pieces;
  }

  const commands: Command[] = [
    { id: 'previous-source-page', label: 'Previous JSON Page', aliases: ['previous source page'], disabled: previousSourceUnavailable, run: previousSource },
    { id: 'next-source-page', label: 'Next JSON Page', aliases: ['next source page'], disabled: nextSourceUnavailable, run: nextSource },
    { id: 'previous-structure-page', label: 'Previous Structure Page', disabled: previousBranchUnavailable, run: previousBranch },
    { id: 'next-structure-page', label: 'Next Structure Page', disabled: nextBranchUnavailable, run: nextBranch },
    { id: 'structure-parent', label: 'Go to Parent Branch', disabled: parentUnavailable, run: goToParent },
    { id: 'source-branch', label: 'Show Current Branch in JSON', aliases: ['jump to source', 'show current branch in source'], disabled: branchUnavailable, run: showBranch },
    { id: 'source-diagnostic', label: 'Show Read-Only Diagnostic', aliases: ['parse error'], disabled: () => diagnostic ? undefined : 'No read-only diagnostic.', run: showDiagnostic },
    { id: 'structure-row', label: 'Go to Row…', disabled: () => branchUnavailable() ?? (rowInput ? undefined : 'All rows are on this page.'), run: () => rowInput?.focus() },
  ];

  export function getCommands() { return commands; }
  export function recordScope() { return !branchUnavailable() ? recordTarget : undefined; }

  function goToChild(event: SubmitEvent) {
    event.preventDefault();
    const form = event.currentTarget as HTMLFormElement;
    const child = Number(new FormData(form).get('child'));
    if (child > 0) browse(scope, child - 1);
  }

  onMount(() => {
    let current = true;
    void ready(id).then(() => {
      if (current) loaded = true;
    }, (error: unknown) => {
      if (current) failure = String(error);
    });
    return () => { current = false; };
  });

  $effect(() => {
    if (!loaded || !showStructure) return;
    const query = { id, scope, offset };
    let current = true;
    paging = true;
    treeError = '';
    void invoke<Page | { diagnostic: Diagnostic }>('large_page', query).then((next) => {
      if (current) result = next;
    }, (error: unknown) => {
      if (current) treeError = String(error);
    }).finally(() => { if (current) paging = false; });
    return () => { current = false; };
  });

  $effect(() => {
    if (!loaded || !showSource) return;
    const query = { id, position, end };
    let current = true;
    sourceError = '';
    void invoke<Source>('large_source', query).then((next) => {
      if (current) {
        source = next;
        sourcePosition = query.position;
      }
    }, (error: unknown) => {
      if (current) sourceError = String(error);
    });
    return () => { current = false; };
  });

  $effect(scrollToJump);

  $effect(() => {
    const node = match?.node;
    if (node !== undefined) structure?.querySelector('[data-node="' + node + '"]')?.scrollIntoView({ block: 'nearest' });
  });
</script>

{#snippet codePieces(page: Source, start: number, end: number)}{#each sourcePieces(page, start, end) as piece}{#if piece.kind}<span class={'json-' + piece.kind}>{piece.text}</span>{:else}{piece.text}{/if}{/each}{/snippet}

<main class="workbench" class:split={view === 'split' && loaded}>
  {#if failure}
    <div class="empty" role="alert">{failure}</div>
  {:else if !loaded}
    <div class="empty" role="status"><span class="busy">Indexing JSON…</span></div>
  {:else}
    {#if showSource}
      <section class="pane source-pane" aria-label="Read-only JSON" tabindex="-1">
        <div class="pane-head">
          <h2>JSON</h2>
          {#if source}<span>
            {#if end !== undefined && end > source.end && sourcePosition === position}Selection continues · {/if}
            Bytes {(source.start + 1).toLocaleString()}–{source.end.toLocaleString()} of {bytes.toLocaleString()}
          </span>{/if}
        </div>
        {#if sourceError}
          <div class="empty" role="alert">{sourceError}</div>
        {:else if source}
          {#key source}
            <pre class="large-source" tabindex="-1"><code>{@render codePieces(source, 0, source.anchor)}<mark class:range={source.highlight_end !== null && source.highlight_end > source.anchor} bind:this={marker}><span class="jump-start" bind:this={jumpStart} aria-hidden="true"></span>{@render codePieces(source, source.anchor, markEnd)}</mark>{@render codePieces(source, markEnd, source.text.length)}</code></pre>
          {/key}
          <nav class="page-nav" aria-label="JSON pages">
            <button type="button" disabled={Boolean(previousSourceUnavailable())} onclick={previousSource}>Previous</button>
            <button type="button" disabled={Boolean(nextSourceUnavailable())} onclick={nextSource}>Next</button>
          </nav>
        {:else}
          <div class="empty" role="status"><span class="busy">Reading source…</span></div>
        {/if}
      </section>
    {/if}

    {#if showStructure}
      <section class="pane structure-pane" aria-label="Read-only structure" tabindex="-1">
        <div class="pane-head">
          <h2>Structure</h2>
          {#if page}<span>{page.scope.children.toLocaleString()} children</span>{/if}
        </div>
        {#if treeError}
          <div class="empty" role="alert">{treeError}</div>
        {:else if diagnostic}
          <div class="empty" role="alert">
            <p>{diagnostic.message}</p>
            <button type="button" onclick={showDiagnostic}>Show in JSON</button>
          </div>
        {:else if page}
          <nav class="page-nav" aria-label="Current branch">
            {#if page.parent !== null}
              <button type="button" disabled={Boolean(parentUnavailable())} onclick={goToParent}>Parent</button>
            {/if}
            <button type="button" class="branch-name" class:matched={match?.node === page.scope.id || isShown(page.scope)}
              title={`Show ${page.scope.label || 'empty key'} in JSON`} disabled={Boolean(branchUnavailable())} onclick={showBranch}>
              {page.scope.label || '""'}
            </button>
            {#if recordTarget !== undefined}
              {@const array = recordTarget}
              {@const label = array === scope || array === match?.node ? 'Open records table' : 'Open containing records table'}
              <button type="button" class="icon-button" aria-label={label} title={label}
                disabled={Boolean(branchUnavailable())} onclick={() => records(array)}>
                <span class="table-icon" aria-hidden="true"></span>
              </button>
            {/if}
          </nav>
          {#key page}
            <div bind:this={structure} class="tree-scroll" aria-busy={paging} tabindex="-1">
              {#if page.rows.length === 0}
                <div class="leaf-value"><code>{page.scope.preview}</code></div>
              {:else}
                {#each page.rows as row (row.id)}
                  {@const marked = match?.node === row.id || isShown(row)}
                  {@const label = row.label || 'empty key'}
                  <div class="large-row" class:matched={marked} data-node={row.id} aria-current={marked ? 'true' : undefined}>
                    {#if row.children > 0}
                      <button type="button" class="branch" title={`Open children of ${label}`} aria-label={`Open children of ${label}`} disabled={paging}
                        onclick={() => browse(row.id, 0)}>›</button>
                    {:else}
                      <span class="leaf" aria-hidden="true">·</span>
                    {/if}
                    <button type="button" class="row-reveal" title={`Show ${label} in JSON`} disabled={paging} onclick={() => showRow(row)}>
                      <span class="node-label">{row.label || '""'}</span>
                      <span class={`node-value ${row.kind}`}>{row.preview}</span>
                      {#if row.duplicate}<span class="duplicate">duplicate</span>{/if}
                    </button>
                    {#if row.kind === 'array'}
                      <button type="button" class="icon-button" aria-label={`Open records table for ${label}`} title={`Open records table for ${label}`} onclick={() => records(row.id)}>
                        <span class="table-icon" aria-hidden="true"></span>
                      </button>
                    {/if}
                  </div>
                {/each}
              {/if}
            </div>
          {/key}
          {#if page.scope.children > page.rows.length || page.offset > 0}
            <nav class="page-nav" aria-label="Structure pages">
              <button type="button" disabled={Boolean(previousBranchUnavailable())} onclick={previousBranch}>Previous</button>
              <span>{(page.offset + 1).toLocaleString()}–{(page.offset + page.rows.length).toLocaleString()}</span>
              <button type="button" disabled={Boolean(nextBranchUnavailable())} onclick={nextBranch}>Next</button>
              <form onsubmit={goToChild}>
                <input bind:this={rowInput} type="number" name="child" min="1" max={page.scope.children}
                  placeholder="Row" aria-label="Go to row number" required />
                <button type="submit" disabled={paging}>Go</button>
              </form>
            </nav>
          {/if}
        {:else}
          <div class="empty" role="status"><span class="busy">Reading structure…</span></div>
        {/if}
      </section>
    {/if}
  {/if}
</main>

<style>
  .large-source { flex: 1; min-height: 0; margin: 0; padding: 12px 16px; overflow: auto; white-space: pre-wrap; overflow-wrap: anywhere; font: 13px/1.72 var(--mono); }
  mark { background: var(--highlight); color: inherit; }
  mark.range { box-shadow: inset 0 -1px var(--accent); }
  .jump-start { display: inline-block; width: 0; height: 1em; vertical-align: text-bottom; }
  .large-source :global(.json-key) { color: var(--key); }
  .large-source :global(.json-string) { color: var(--string); }
  .large-source :global(.json-number) { color: var(--number); }
  .large-source :global(.json-literal) { color: var(--literal); }
  .page-nav, .large-row { display: flex; align-items: center; gap: 8px; padding: 4px 12px; }
  .page-nav { min-height: 40px; border-top: 1px solid var(--line); }
  .branch-name { min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .page-nav span, .branch-name, .leaf-value, .large-row { font: 12px var(--mono); }
  .page-nav { flex-wrap: wrap; }
  .page-nav form { display: flex; gap: 4px; margin-left: auto; }
  .page-nav input { width: 70px; border: 1px solid var(--edge); border-radius: var(--radius); padding: 3px 5px; background: var(--source); color: var(--text); }
  .leaf-value { padding: 12px; }
  .large-row { position: relative; min-height: 32px; }
  .matched { background: var(--selection); }
  .row-reveal { display: flex; align-items: center; flex: 1; gap: 8px; min-width: 0; border: 0; padding: 0; white-space: nowrap; }
  .row-reveal:not(:disabled):hover { background: transparent; }
  .row-reveal::after { content: ''; position: absolute; inset: 0; }
  .large-row > :is(.branch, .icon-button) { position: relative; z-index: 1; flex: none; }
</style>
