<script lang="ts">
  import { onMount } from 'svelte';
  import { invoke } from '@tauri-apps/api/core';

  type Row = { id: number; label: string; kind: string; preview: string; children: number; start: number; duplicate: boolean };
  type Page = { scope: Row; parent: number | null; parentOffset: number; offset: number; rows: Row[] };
  type Diagnostic = { message: string; offset: number };
  type Source = { text: string; start: number; end: number; anchor: number };

  let { id, bytes, view, scope, offset, position, ready, browse, locate, jump }: {
    id: number;
    bytes: number;
    view: 'source' | 'split' | 'tree';
    scope: number;
    offset: number;
    position: number;
    ready: (id: number) => Promise<void>;
    browse: (scope: number, offset: number) => void;
    locate: (position: number) => void;
    jump: (position: number) => void;
  } = $props();

  let loaded = $state(false);
  let failure = $state('');
  let result = $state.raw<Page | { diagnostic: Diagnostic }>();
  let source = $state.raw<Source>();
  let treeError = $state('');
  let sourceError = $state('');
  let paging = $state(false);
  let marker = $state<HTMLElement>();
  const page = $derived(result && 'rows' in result ? result : undefined);
  const diagnostic = $derived(result && 'diagnostic' in result ? result.diagnostic : undefined);
  const markLength = $derived((source?.text.codePointAt(source.anchor) ?? 0) > 0xffff ? 2 : 1);
  const showSource = $derived(view !== 'tree');
  const showStructure = $derived(view !== 'source');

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
    const query = { id, position };
    let current = true;
    sourceError = '';
    void invoke<Source>('large_source', query).then((next) => {
      if (current) source = next;
    }, (error: unknown) => {
      if (current) sourceError = String(error);
    });
    return () => { current = false; };
  });

  $effect(() => {
    marker?.scrollIntoView({ block: 'nearest' });
  });
</script>

<main class="workbench" class:split={view === 'split' && loaded}>
  {#if failure}
    <div class="empty" role="alert">{failure}</div>
  {:else if !loaded}
    <div class="empty" role="status"><span class="busy">Indexing JSON…</span></div>
  {:else}
    {#if showSource}
      <section class="pane source-pane" aria-label="Read-only source">
        <div class="pane-head">
          <h2>Source</h2>
          {#if source}<span>Bytes {(source.start + 1).toLocaleString()}–{source.end.toLocaleString()} of {bytes.toLocaleString()}</span>{/if}
        </div>
        {#if sourceError}
          <div class="empty" role="alert">{sourceError}</div>
        {:else if source}
          {#key source}
            <pre class="large-source"><code>{source.text.slice(0, source.anchor)}<mark bind:this={marker}>{source.text.slice(source.anchor, source.anchor + markLength)}</mark>{source.text.slice(source.anchor + markLength)}</code></pre>
          {/key}
          <nav class="page-nav" aria-label="Source pages">
            <button type="button" disabled={source.start === 0} onclick={() => locate(Math.max(0, source!.start - 8192))}>Previous</button>
            <button type="button" disabled={source.end >= bytes} onclick={() => locate(source!.end)}>Next</button>
          </nav>
        {:else}
          <div class="empty" role="status"><span class="busy">Reading source…</span></div>
        {/if}
      </section>
    {/if}

    {#if showStructure}
      <section class="pane structure-pane" aria-label="Read-only structure">
        <div class="pane-head">
          <h2>Structure</h2>
          {#if page}<span>{page.scope.children.toLocaleString()} children</span>{/if}
        </div>
        {#if treeError}
          <div class="empty" role="alert">{treeError}</div>
        {:else if diagnostic}
          <div class="empty" role="alert">
            <p>{diagnostic.message}</p>
            <button type="button" onclick={() => jump(diagnostic.offset)}>Show in source</button>
          </div>
        {:else if page}
          <nav class="page-nav" aria-label="Current branch">
            {#if page.parent !== null}
              <button type="button" disabled={paging} onclick={() => browse(page!.parent!, page!.parentOffset)}>Parent</button>
            {/if}
            <code title={page.scope.label}>{page.scope.label}</code>
            <button type="button" onclick={() => jump(page!.scope.start)}>Show in source</button>
          </nav>
          {#key page}
            <div class="tree-scroll" aria-busy={paging}>
              {#if page.rows.length === 0}
                <div class="leaf-value"><code>{page.scope.preview}</code></div>
              {:else}
                {#each page.rows as row (row.id)}
                  <div class="large-row">
                    {#if row.children > 0}
                      <button type="button" class="node-label" title={row.label} disabled={paging}
                        onclick={() => browse(row.id, 0)}>› {row.label || '""'}</button>
                    {:else}
                      <span class="node-label" title={row.label}>{row.label || '""'}</span>
                    {/if}
                    <span class={`node-value ${row.kind}`} title={row.preview}>{row.preview}</span>
                    {#if row.duplicate}<span class="duplicate">duplicate</span>{/if}
                    <button type="button" class="row-source" aria-label={`Show ${row.label || 'empty key'} in source`} onclick={() => jump(row.start)}>Source</button>
                  </div>
                {/each}
              {/if}
            </div>
          {/key}
          {#if page.scope.children > page.rows.length || page.offset > 0}
            <nav class="page-nav" aria-label="Structure pages">
              <button type="button" disabled={paging || page.offset === 0} onclick={() => browse(scope, Math.max(0, page!.offset - page!.rows.length))}>Previous</button>
              <span>{(page.offset + 1).toLocaleString()}–{(page.offset + page.rows.length).toLocaleString()}</span>
              <button type="button" disabled={paging || page.offset + page.rows.length >= page.scope.children}
                onclick={() => browse(scope, page!.offset + page!.rows.length)}>Next</button>
              <form onsubmit={goToChild}>
                <input type="number" name="child" min="1" max={page.scope.children}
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
  .large-source { flex: 1; min-height: 0; margin: 0; padding: 12px 15px; overflow: auto; white-space: pre-wrap; overflow-wrap: anywhere; font: 13px/1.65 var(--mono); }
  mark { background: #474c35; color: var(--text); }
  .page-nav, .large-row { display: flex; align-items: center; gap: 8px; padding: 4px 12px; }
  .page-nav { min-height: 40px; border-top: 1px solid var(--line); }
  .page-nav code { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .page-nav span, .leaf-value, .large-row { font: 12px var(--mono); }
  .page-nav { flex-wrap: wrap; }
  .page-nav form { display: flex; gap: 4px; margin-left: auto; }
  .page-nav input { width: 70px; border: 1px solid var(--line); border-radius: 4px; padding: 3px 5px; background: var(--source); color: var(--text); }
  .leaf-value { padding: 12px; }
  .large-row { min-height: 32px; }
  .large-row:hover { background: #2d3028; }
  .row-source { margin-left: auto; }
</style>
