<script module lang="ts">
  export type GraphState = { root: number; offsets: Record<number, number>; scroll?: number };
  export type GraphNode = { id: number; label: string; kind: string; preview: string; children: number; start: number; end: number };
</script>

<script lang="ts">
  import { tick, untrack } from 'svelte';
  import { invoke } from '@tauri-apps/api/core';
  import type { Node } from './tree';

  type Branch = { scope: GraphNode; parent: number | null; offset: number; rows: GraphNode[] };
  const pageSize = 10;
  const maxBranches = 6;
  let { id, nodes, large, ready, state: graphState, location, save, choose, reveal }: {
    id: number; nodes: readonly Node[]; large: boolean; ready: boolean; state: GraphState;
    location?: number;
    save: (state: GraphState) => void;
    choose: (node: GraphNode) => void;
    reveal: (node: GraphNode, pane: 'source' | 'tree') => void;
  } = $props();

  let viewport = $state<HTMLDivElement>();
  let heading = $state<HTMLElement>();
  let pages = $state.raw<Record<number, Branch>>({});
  let error = $state('');
  let pending = $state(false);
  let cached = new Map<string, Branch>();
  const root = $derived(graphState.root);
  const offsets = $derived(graphState.offsets);
  const branchCount = $derived(Object.keys(offsets).length);
  const page = $derived(pages[root]);
  const selectedNode = $derived.by(() => {
    if (location === undefined || !page) return;
    let nearest: GraphNode | undefined;
    for (const branch of Object.values(pages)) {
      for (const node of [branch.scope, ...branch.rows]) {
        if (node.start <= location && location < node.end
          && (!nearest || node.end - node.start < nearest.end - nearest.start)) nearest = node;
      }
    }
    return nearest?.id;
  });

  function draftPage(structure: readonly Node[], id: number, start: number): Branch | undefined {
    const node = structure[id];
    if (!node) return;
    const asRow = (id: number) => {
      const { label, kind, preview, children, entryStart: start, end } = structure[id];
      return { id, label, kind, preview, children, start, end };
    };
    const rows: GraphNode[] = [];
    for (let child = id + 1, i = 0; child < node.next && i < start + pageSize; child = structure[child].next, i++) {
      if (i >= start) rows.push(asRow(child));
    }
    return { scope: asRow(id), parent: node.parent, offset: start, rows };
  }

  $effect(() => {
    if (!ready) return;
    const branchIds = [root, ...Object.keys(offsets).map(Number).filter(id => id !== root)];
    const requests = branchIds.map(id => [id, offsets[id] ?? 0] as const);
    if (!large) {
      const current = nodes;
      pages = Object.fromEntries(requests.flatMap(([id, offset]) => {
        const branch = draftPage(current, id, offset);
        return branch ? [[id, branch]] : [];
      }));
      return;
    }

    let live = true;
    error = '';
    const previous = cached;
    const loaded = new Map<string, Branch>();
    pending = true;
    void Promise.all(requests.map(async ([scope, offset]) => {
      const key = scope + ':' + Math.floor(offset / 200);
      let branch = previous.get(key);
      if (!branch) {
        const result = await invoke<Branch | { diagnostic: { message: string } }>('large_page', { id, scope, offset });
        if ('diagnostic' in result) throw new Error(result.diagnostic.message);
        branch = result;
      }
      loaded.set(key, branch);
      const start = offset - branch.offset;
      return [scope, { ...branch, offset, rows: branch.rows.slice(start, start + pageSize) }] as const;
    })).then((result) => {
      if (live) {
        cached = loaded;
        pages = Object.fromEntries(result);
      }
    }).catch(reason => { if (live) error = String(reason); })
      .finally(() => { if (live) pending = false; });
    return () => { live = false; };
  });

  $effect(() => {
    if (!viewport || !page) return;
    const element = viewport;
    const saved = untrack(() => graphState.scroll ?? 0);
    void tick().then(() => { if (viewport === element && element.scrollTop === 0) element.scrollTop = saved; });
  });

  export async function focus() { await tick(); heading?.focus(); }

  function center(id: number) {
    save({ ...graphState, root: id, offsets: {}, scroll: 0 });
    if (viewport) viewport.scrollTop = 0;
    void focus();
  }

  function changePage(id: number, offset: number) {
    save({ ...graphState, offsets: { ...offsets, [id]: offset } });
  }

  function toggle(id: number) {
    if (!(id in offsets)) {
      changePage(id, 0);
      return;
    }
    const next = { ...offsets };
    forgetBranch(id, next);
    save({ ...graphState, offsets: next });
  }

  function forgetBranch(id: number, next: GraphState['offsets']) {
    delete next[id];
    for (const child of pages[id]?.rows ?? []) if (child.id in next) forgetBranch(child.id, next);
  }

  function paginate(branch: Branch, offset: number) {
    const next = { ...offsets, [branch.scope.id]: offset };
    for (const child of branch.rows) forgetBranch(child.id, next);
    save({ ...graphState, offsets: next });
  }
</script>

{#snippet value(node: GraphNode, isRoot: boolean)}
  <div class="graph-node" class:current={node.id === selectedNode}>
    <button type="button" class="node-name" aria-current={node.id === selectedNode ? 'true' : undefined}
      onclick={() => choose(node)} title={node.label || (node.id === 0 ? 'Root' : 'Empty key')}>
      <span>{node.label || (node.id === 0 ? 'Root' : 'Empty key')}</span>
      <code class={node.kind}>{node.preview || node.kind}</code>
    </button>
    <div class="node-actions">
      {#if !isRoot && node.children}
        <button type="button" aria-expanded={node.id in offsets} disabled={!(node.id in offsets) && branchCount >= maxBranches}
          title={branchCount >= maxBranches ? 'Collapse or center a branch to show more nodes' : undefined}
          onclick={() => toggle(node.id)}>{node.id in offsets ? 'Collapse' : 'Expand'}</button>
        <button type="button" onclick={() => center(node.id)}>Center branch</button>
      {/if}
      <button type="button" onclick={() => reveal(node, 'tree')}>Show in Structure</button>
      <button type="button" onclick={() => reveal(node, 'source')}>Show in Source</button>
    </div>
  </div>
{/snippet}

{#snippet children(branch: Branch)}
  {#if branch.rows.length}
    <ul aria-label={'Children of ' + (branch.scope.label || 'root')}>
      {#each branch.rows as node (node.id)}
        <li>
          {@render value(node, false)}
          {#if node.id in offsets && pages[node.id]}
            {@render children(pages[node.id])}
          {/if}
        </li>
      {/each}
      {#if branch.scope.children > pageSize}
        <li class="graph-pages">
          <button type="button" disabled={!branch.offset || pending} onclick={() => paginate(branch, branch.offset - pageSize)}>Previous children</button>
          <span>{branch.offset + 1}–{branch.offset + branch.rows.length} of {branch.scope.children.toLocaleString()}</span>
          <button type="button" disabled={branch.offset + branch.rows.length >= branch.scope.children || pending}
            onclick={() => paginate(branch, branch.offset + pageSize)}>Next children</button>
        </li>
      {/if}
    </ul>
  {/if}
{/snippet}

<section class="graph-pane" aria-label="JSON Graph">
  <div class="graph-toolbar">
    <h2 tabindex="-1" bind:this={heading}>Graph</h2>
    {#if branchCount >= maxBranches}<span>Collapse or center a branch to show more nodes.</span>{/if}
    {#if root !== 0}<button type="button" onclick={() => center(0)}>Document root</button>{/if}
    {#if page?.parent != null}<button type="button" onclick={() => center(page.parent ?? 0)}>Parent value</button>{/if}
  </div>
  <div class="graph-viewport" bind:this={viewport} aria-busy={pending}
    onscroll={() => { if (viewport && !pending && viewport.scrollTop !== (graphState.scroll ?? 0)) save({ ...graphState, scroll: viewport.scrollTop }); }}>
    {#if error}
      <p class="graph-status" role="alert">{error}</p>
    {:else if page}
      {@render value(page.scope, true)}
      {@render children(page)}
    {:else}
      <p class="graph-status" role="status">{pending || !ready ? 'Reading structure…' : 'Graph needs valid JSON.'}</p>
    {/if}
  </div>
</section>

<style>
  .graph-pane { flex: 1; min-height: 0; display: flex; flex-direction: column; background: var(--source); }
  .graph-toolbar { display: flex; gap: .5rem; align-items: center; padding: .55rem 1rem; background: var(--panel); border-bottom: 1px solid var(--line); }
  h2 { margin: 0 auto 0 0; }
  .graph-viewport { flex: 1; min-height: 0; overflow: auto; padding: 1.3rem; }
  .graph-status { color: var(--subtle); }
  ul { position: relative; list-style: none; margin: 0; padding: .5rem 0 .15rem 1.5rem; }
  li { position: relative; padding: .2rem 0; min-width: max-content; }
  li::before { content: ''; position: absolute; top: 0; left: -.85rem; width: .85rem; height: 100%; border-left: 1px solid var(--edge); }
  li::after { content: ''; position: absolute; top: 1.15rem; left: -.85rem; width: .85rem; border-top: 1px solid var(--edge); }
  li:last-child::before { height: 1.15rem; }
  .graph-node { display: flex; width: max-content; align-items: center; gap: .4rem; }
  .node-name { display: inline-flex; min-width: 15rem; gap: 1rem; justify-content: space-between; padding: .4rem .65rem; font-family: var(--mono); background: var(--panel); }
  .node-name :is(span, code) { max-width: 18rem; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .current .node-name { background: var(--selection); border-color: var(--accent); }
  .node-actions, .graph-pages { display: flex; align-items: center; gap: .35rem; }
  .node-actions button { border-color: transparent; }
  .graph-pages span { padding-inline: .3rem; color: var(--subtle); }
</style>
