<script lang="ts">
  import { onMount, tick, untrack } from 'svelte';
  import { invoke } from '@tauri-apps/api/core';
  import type { Command } from './commands';
  import type { FindTarget } from './Find.svelte';
  import type { PayloadFormat } from './payload';
  import type { Breadcrumb } from './tree';
  import Workbench from './Workbench.svelte';
  import Breadcrumbs from './Breadcrumbs.svelte';
  import { sourceByteAt, sourcePieces, visibleFolds, type SourceFold, type SourceGroup, type SourceContainer, type SourcePage as Source, type SourcePiece } from './source-page';

  import { RowWindow } from './row-window.svelte';

  type Row = { id: number; label: string; kind: string; preview: string; children: number; start: number; end: number; duplicate: boolean; path?: string; records?: number | null };
  type Page = { scope: Row; parent: number | null; parentOffset: number; offset: number; rows: Row[] };
  type Diagnostic = { message: string; offset: number };
  let { id, bytes, format, view, scope, offset, position, end, match, formatted, diskOnly, diskStructure, sourceJump, storedFolds, ready, browse, jump, records, resume, remember,
    selectedNode, sourceSelected, share = $bindable(), commit }: {
    id: number;
    bytes: number;
    format: PayloadFormat;
    view: 'source' | 'split' | 'tree';
    scope: number;
    selectedNode: number | null;
    share: number;
    commit: () => void;
    offset: number;
    position: number;
    end?: number;
    match?: FindTarget;
    formatted: boolean;
    diskOnly: boolean;
    diskStructure: boolean;
    sourceJump: number;
    storedFolds: { raw: SourceFold[]; preview: SourceFold[] };
    ready: (id: number) => Promise<void>;
    browse: (scope: number, offset: number, row?: Row) => void;
    jump: (start: number, end: number, node?: number) => void;
    sourceSelected: (start: number, end: number) => void;
    records: (scope: number) => void;
    resume: () => { row?: number; byte?: number };
    remember: (field: 'scrollRow' | 'scrollByte', position: number) => void;
  } = $props();

  let loaded = $state(false);
  let failure = $state('');
  let result = $state.raw<Page | { diagnostic: Diagnostic }>();
  let source = $state.raw<Source>();
  let chunks = $state.raw<Source[]>([]);
  let sourceViewport = $state<HTMLDivElement>();
  let sourceRequest = $state(0);
  let foldAnchor: number | undefined;
  let seenJump = untrack(() => sourceJump);
  let collapsed = $state.raw<SourceFold[]>([]);
  const collapsedStarts = $derived(new Set(collapsed.map(([open]) => open)));
  let copyError = $state('');
  let sourceEpoch = 0;
  let loadingSource = false;
  let fetchingChunk = false;
  let sourceFormatted = false;
  let sourcePosition = $state<number>();
  let treeError = $state('');
  let sourceError = $state('');
  let paging = $state(false);
  let marker = $state<HTMLElement>();
  let jumpStart = $state<HTMLElement>();
  let structure = $state<HTMLDivElement>();
  let structureHeight = $state(0);
  const rows = new RowWindow<Row>(200, 36);
  let rowInput = $state<HTMLInputElement>();
  const page = $derived(result && 'rows' in result ? result : undefined);
  const diagnostic = $derived(result && 'diagnostic' in result ? result.diagnostic : undefined);
  const rendered = $derived(chunks.map((chunk, index) => ({
    chunk, groups: sourcePieces(chunk, index === 0, chunk === source),
  })));
  const showSource = $derived(view !== 'tree');
  const showStructure = $derived(view !== 'source');
  const sourceEnd = $derived(chunks.at(-1)?.end ?? source?.end ?? 0);
  let breadcrumb = $state.raw<{ node: number; items: Breadcrumb[] }>();
  const selection = $derived(selectedNode ?? scope);
  const breadcrumbs = $derived(breadcrumb?.node === selection ? breadcrumb.items : []);
  const recordTarget = $derived(diskStructure ? undefined :
    match?.records ?? page?.scope.records ?? (page?.scope.kind === 'array' ? scope : undefined));
  const sourceUnavailable = () => showSource && source && sourcePosition === position && !sourceError ? undefined : 'Open the Source pane and wait for its page.';
  const branchUnavailable = () => showStructure && page && !paging && !treeError ? undefined : 'Open Structure and wait for its page.';
  const previousSourceUnavailable = () => sourceUnavailable() ?? (!sourceViewport?.scrollTop && chunks[0]?.previous == null ? 'Already at the beginning of the source.' : undefined);
  const nextSourceUnavailable = () => sourceUnavailable() ?? (chunks.at(-1)?.next == null && atSourceEnd() ? 'Already at the end of the source.' : undefined);
  const previousBranchUnavailable = () => branchUnavailable() ?? (structure?.scrollTop ? undefined : 'Already at the first row.');
  const nextBranchUnavailable = () => branchUnavailable() ?? (rows.after === 0 ? 'Already at the last rows.' : undefined);
  const parentUnavailable = () => branchUnavailable() ?? (page?.parent == null ? 'This branch has no parent.' : undefined);

  function atSourceEnd() {
    return sourceViewport && sourceViewport.scrollHeight - sourceViewport.scrollTop - sourceViewport.clientHeight < 2;
  }

  function scrollSource(direction: number) {
    if (sourceViewport) {
      sourceViewport.scrollBy(0, direction * sourceViewport.clientHeight);
      void fillSource(direction);
    }
  }

  function sourceScrolled() {
    if (!sourceViewport || loadingSource || fetchingChunk || sourcePosition !== position) return;
    const top = sourceViewport.getBoundingClientRect().top + 16;
    let at = chunks[0]?.start;
    for (const anchor of sourceViewport.querySelectorAll<HTMLElement>('.chunk-start')) {
      if (anchor.getBoundingClientRect().top > top) break;
      at = Number(anchor.dataset.byte);
    }
    if (at !== undefined) remember('scrollByte', at);
    void fillSource();
  }

  async function fillSource(direction = 0) {
    if (!sourceViewport || loadingSource || fetchingChunk || !chunks.length || sourceFormatted !== formatted || sourcePosition !== position) return;
    const viewport = sourceViewport;
    const { scrollTop, clientHeight, scrollHeight } = viewport;
    if (!clientHeight) return;
    const above = chunks[0].previous;
    const below = chunks.at(-1)?.next;
    const prepend = direction < 0 || (direction === 0 && (below == null || scrollHeight - clientHeight - scrollTop > 240));
    const request = prepend ? (scrollTop < 240 ? above : null) : (scrollHeight - clientHeight - scrollTop < 240 ? below : null);
    if (request == null) return;
    const epoch = sourceEpoch;
    fetchingChunk = true;
    let needsMore = false;
    try {
      const selectionEnd = source && end !== undefined && request >= source.end && request < end ? end : undefined;
      const next = await invoke<Source>('large_source', { id, position: request, end: selectionEnd, formatted, folds: visibleFolds(collapsed) });
      if (epoch !== sourceEpoch || viewport !== sourceViewport) return;
      const previous = chunks;
      const retained = prepend ? previous.slice(0, 4) : previous.slice(-4);
      const anchor = viewport.querySelector('[data-byte="' + retained[0].start + '"]');
      const top = anchor?.getBoundingClientRect().top;
      chunks = prepend ? [next, ...retained] : [...retained, next];
      await tick();
      if (epoch !== sourceEpoch || viewport !== sourceViewport) return;
      if (top !== undefined && anchor) viewport.scrollTop += anchor.getBoundingClientRect().top - top;
      needsMore = chunks.length < 5 && viewport.scrollHeight <= viewport.clientHeight && chunks.at(-1)?.next != null;
    } catch (error) {
      if (epoch === sourceEpoch) sourceError = String(error);
    } finally {
      if (epoch === sourceEpoch) fetchingChunk = false;
    }
    if (needsMore) void fillSource(1);
  }

  function previousBranch() { if (!previousBranchUnavailable()) structure?.scrollBy(0, -structureHeight); }
  function nextBranch() { if (!nextBranchUnavailable()) structure?.scrollBy(0, structureHeight); }
  function goToParent() { if (!parentUnavailable() && page?.parent != null) browse(page.parent, page.parentOffset); }
  async function goToAncestor(item: Breadcrumb, child: Breadcrumb) {
    if (!structure || !page || branchUnavailable()) return;
    if (item.id === scope) {
      rows.seek(structure, child.position, page.scope.children);
      refreshRows();
      showBranch();
    } else browse(item.id, child.position);
    await tick();
    structure?.focus({ preventScroll: true });
  }
  function scrollToJump() {
    if (marker?.classList.contains('range')) jumpStart?.scrollIntoView({ block: 'center' });
    else marker?.scrollIntoView({ block: 'nearest' });
  }

  function showRow(row: Row) {
    jump(row.start, row.end, row.id);
  }

  function isShown(row: Row) { return showSource && position === row.start && end === row.end; }
  function showBranch() { if (!branchUnavailable() && page) showRow(page.scope); }
  function showDiagnostic() { if (diagnostic) jump(diagnostic.offset, diagnostic.offset); }

  function toggleFold(container: SourceContainer) {
    if (!sourceViewport || sourceFormatted !== formatted) return;
    const mode = formatted ? 'preview' : 'raw';
    storedFolds[mode] = collapsedStarts.has(container.start)
      ? collapsed.filter(([open]) => open !== container.start)
      : [...collapsed, [container.start, container.close] as SourceFold].sort(([left], [right]) => left - right);
    foldAnchor = container.start;
    sourceRequest++;
  }

  function copySource(event: ClipboardEvent) {
    const selection = window.getSelection();
    if (!selection?.rangeCount || selection.isCollapsed || !sourceViewport?.contains(selection.anchorNode)
      || !sourceViewport.contains(selection.focusNode)) return;
    const fragment = selection.getRangeAt(0).cloneContents();
    const insertions = fragment.querySelectorAll('[data-preview-gap]');
    if (insertions.length && event.clipboardData) {
      insertions.forEach(node => node.remove());
      event.clipboardData.setData('text/plain', fragment.textContent ?? '');
      event.preventDefault();
      return;
    }
    const placeholders = [...fragment.querySelectorAll<HTMLElement>('[data-source-fold]')];
    if (!placeholders.length) return;
    const ranges = placeholders.map(node => collapsed.find(([open]) => open === Number(node.dataset.sourceFold)));
    if (ranges.some(range => !range)) return;
    event.preventDefault();
    copyError = '';
    const text = invoke<string[]>('copy_source_folds', { id, folds: ranges, formatted: sourceFormatted }).then(values => {
      placeholders.forEach((node, index) => node.replaceWith(values[index]));
      return fragment.textContent ?? '';
    });
    const write = typeof ClipboardItem !== 'undefined' && navigator.clipboard.write
      ? navigator.clipboard.write([new ClipboardItem({ 'text/plain': text.then(value => new Blob([value], { type: 'text/plain' })) })])
      : text.then(value => navigator.clipboard.writeText(value));
    void Promise.all([text, write]).catch(() => { copyError = 'Could not copy the folded JSON.'; });
  }

  function captureSourceSelection() {
    if (format !== 'json' || !sourceViewport) return;
    const selection = window.getSelection();
    if (!selection?.rangeCount) return;
    const range = selection.getRangeAt(0);
    const positionOf = (node: Node, offset: number) => {
      if (!(node instanceof Text) || !sourceViewport?.contains(node)) return;
      const piece = node.parentElement;
      const from = piece?.dataset.sourceOffset;
      if (!piece || from === undefined) return;
      const start = Number(piece.closest<HTMLElement>('[data-source-chunk]')?.dataset.sourceChunk);
      const chunk = chunks.find(chunk => chunk.start === start);
      if (chunk) return sourceByteAt(chunk, Number(from) + offset);
    };
    const start = positionOf(range.startContainer, range.startOffset);
    const finish = positionOf(range.endContainer, range.endOffset);
    if (start !== undefined && finish !== undefined) sourceSelected(start, finish);
  }

  const commands: Command[] = [
    { id: 'previous-source-page', label: 'Scroll Source Up', aliases: ['previous source page', 'previous json page'], disabled: previousSourceUnavailable, run: () => scrollSource(-1) },
    { id: 'next-source-page', label: 'Scroll Source Down', aliases: ['next source page', 'next json page'], disabled: nextSourceUnavailable, run: () => scrollSource(1) },
    { id: 'previous-structure-page', label: 'Scroll Structure Up', aliases: ['previous structure page'], disabled: previousBranchUnavailable, run: previousBranch },
    { id: 'next-structure-page', label: 'Scroll Structure Down', aliases: ['next structure page'], disabled: nextBranchUnavailable, run: nextBranch },
    { id: 'structure-parent', label: 'Go to Parent Branch', disabled: parentUnavailable, run: goToParent },
    { id: 'source-branch', label: 'Show Current Branch in Source', aliases: ['jump to source', 'show current branch in JSON'], disabled: branchUnavailable, run: showBranch },
    { id: 'source-diagnostic', label: 'Show Read-Only Diagnostic', aliases: ['parse error'], disabled: () => diagnostic ? undefined : 'No read-only diagnostic.', run: showDiagnostic },
    { id: 'structure-row', label: 'Go to Row…', disabled: () => branchUnavailable() ?? (rowInput ? undefined : 'This branch has no rows.'), run: () => rowInput?.focus() },
  ];

  export function getCommands() { return commands; }
  export function recordScope() { return !branchUnavailable() ? recordTarget : undefined; }

  function goToChild(event: SubmitEvent) {
    event.preventDefault();
    const form = event.currentTarget as HTMLFormElement;
    const child = Number(new FormData(form).get('child'));
    if (child > 0 && page && structure) {
      rows.seek(structure, child - 1, page.scope.children);
      refreshRows();
    }
  }

  function goToByte(event: SubmitEvent) {
    event.preventDefault();
    const byte = Number(new FormData(event.currentTarget as HTMLFormElement).get('byte'));
    if (Number.isSafeInteger(byte) && byte >= 1 && byte <= bytes) jump(byte - 1, byte - 1);
  }

  function refreshRows() {
    if (!page || !structure) return;
    const branch = page.scope.id;
    rows.update(structure, page.scope.children, async (offset) => {
      const result = await invoke<Page | { diagnostic: Diagnostic }>('large_page', { id, scope: branch, offset });
      if ('diagnostic' in result) throw new Error(result.diagnostic.message);
      return result.rows;
    }, (error) => { treeError = String(error); });
  }

  $effect(() => {
    if (structure && structureHeight > 0 && !paging) untrack(refreshRows);
  });

  $effect(() => {
    if (!loaded || !showStructure) return;
    const node = selection;
    let current = true;
    void invoke<Breadcrumb[]>('large_breadcrumbs', { id, node }).then(items => {
      if (current) breadcrumb = { node, items };
    }).catch(() => {
      if (current) breadcrumb = undefined;
    });
    return () => { current = false; };
  });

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
    const destination = match?.scope === scope ? match : undefined;
    const saved = untrack(() => resume().row);
    const query = { id, scope, offset: saved ?? destination?.offset ?? offset };
    // The explicit destination is reactive, separate from the position saved during scrolling.
    const requested = offset;
    let current = true;
    paging = true;
    treeError = '';
    void invoke<Page | { diagnostic: Diagnostic }>('large_page', query).then(async (next) => {
      if (!current) return;
      result = next;
      if (!('rows' in next)) return;
      rows.reset(next.offset, next.rows, next.scope.children);
      await tick();
      if (!current || !structure || requested !== offset) return;
      const matchRow = saved === undefined ? next.rows.findIndex(row => row.id === destination?.node) : -1;
      rows.seek(structure, matchRow < 0 ? query.offset : next.offset + matchRow, next.scope.children);
      refreshRows();
    }, (error: unknown) => {
      if (current) treeError = String(error);
    }).finally(() => { if (current) paging = false; });
    return () => { current = false; };
  });

  $effect(() => {
    if (!loaded || !showSource) return;
    const target = position;
    const request = sourceRequest;
    const anchor = foldAnchor;
    foldAnchor = undefined;
    const mode = formatted ? 'preview' : 'raw';
    if (seenJump !== sourceJump) {
      seenJump = sourceJump;
      storedFolds[mode] = storedFolds[mode].filter(([open, close]) => close <= target || open + 1 >= (end ?? target + 1));
    }
    collapsed = storedFolds[mode];
    const folds = visibleFolds(storedFolds[mode]);
    const requested = anchor ?? (end === undefined ? untrack(() => resume().byte) ?? target : target);
    const covering = folds.find(([open, close]) => open < requested && requested <= close);
    const query = { id, position: covering?.[0] ?? requested, end: anchor === undefined ? end : undefined, formatted, folds };
    const epoch = ++sourceEpoch;
    loadingSource = true;
    fetchingChunk = false;
    sourceError = '';
    void invoke<Source>('large_source', query).then(async (next) => {
      if (epoch !== sourceEpoch || request !== sourceRequest) return;
      source = next;
      chunks = [next];
      sourcePosition = target;
      sourceFormatted = query.formatted;
      await tick();
      if (epoch !== sourceEpoch) return;
      loadingSource = false;
      if (sourceViewport) sourceViewport.scrollTop = 0;
      if (anchor === undefined) scrollToJump();
      else {
        const button = sourceViewport?.querySelector<HTMLButtonElement>('[data-fold-button="' + anchor + '"]');
        button?.scrollIntoView({ block: 'nearest' });
        button?.focus({ preventScroll: true });
      }
      void fillSource();
    }, (error: unknown) => {
      if (epoch === sourceEpoch) {
        loadingSource = false;
        sourceError = String(error);
      }
    });
    return () => { sourceEpoch++; };
  });

</script>

{#snippet gutter(number: number | undefined, containers: SourceContainer[])}
  <span class="source-gutter" aria-hidden={containers.length ? undefined : 'true'}>{#if number !== undefined}<span class="source-line-number" aria-hidden="true" data-line={number}></span>{/if}{#each containers as container, index (container.start)}{@const folded = collapsedStarts.has(container.start)}<button type="button" class="source-fold-toggle" class:secondary-fold={index > 0} data-fold-button={container.start} aria-label={folded ? 'Expand JSON block' : 'Collapse JSON block'} aria-expanded={!folded} onclick={() => toggleFold(container)}></button>{/each}</span>
{/snippet}

{#snippet codePieces(pieces: SourcePiece[])}{#each pieces as piece}{#if piece.type === 'gutter'}{@render gutter(piece.number, piece.containers)}{:else if piece.type === 'placeholder'}<span class="source-placeholder" data-source-fold={piece.open} aria-label="Folded JSON block">…</span>{:else if piece.inserted}<span data-preview-gap>{piece.text}</span>{:else if piece.syntax || format === 'json'}<span class={piece.syntax ? 'json-' + piece.syntax : undefined} data-source-offset={piece.from}>{piece.text}</span>{:else}{piece.text}{/if}{/each}{/snippet}

{#snippet chunkText(chunk: Source, groups: SourceGroup[])}
  {#each groups as group}
    {#if group.anchor}
      <mark class:range={chunk.highlight_end !== null && chunk.highlight_end > chunk.anchor} bind:this={marker}><span class="jump-start" bind:this={jumpStart} aria-hidden="true"></span>{@render codePieces(group.pieces)}</mark>
    {:else if group.highlight}
      <mark class="range">{@render codePieces(group.pieces)}</mark>
    {:else}
      {@render codePieces(group.pieces)}
    {/if}
  {/each}
{/snippet}

<Workbench split={view === 'split' && loaded && !failure} bind:share {commit}>
{#snippet children(divider)}
  {#if failure}
    <div class="empty" role="alert">{failure}</div>
  {:else if !loaded}
    <div class="empty" role="status"><span class="busy">Reading document…</span></div>
  {:else}
    {#if showSource}
      <section id="workbench-source" class="pane source-pane" aria-label="Read-only Source" tabindex="-1">
        <div class="pane-head">
          <h2>Source</h2>
          {#if copyError}<span role="alert">{copyError}</span>{/if}
          {#if source}<span>
            {#if end !== undefined && end > sourceEnd && sourcePosition === position}Selection continues · {/if}
            Bytes {((chunks[0]?.start ?? source.start) + 1).toLocaleString()}–{sourceEnd.toLocaleString()} of {bytes.toLocaleString()}
          </span>{/if}
          {#if diskOnly || diskStructure}
            <form class="page-step" aria-label="Source byte navigation" onsubmit={goToByte}>
              <input type="number" name="byte" min="1" max={bytes} placeholder="Go to byte" aria-label="Byte number" required />
            </form>
          {/if}
        </div>
        {#if sourceError}
          <div class="empty" role="alert">{sourceError}</div>
        {:else if source}
          <!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions (The Source viewport supports keyboard scrolling and text selections.) -->
          <div class="large-source virtual-scroll" role="region" aria-label="Source text" tabindex="0" bind:this={sourceViewport} onwheel={(event) => void fillSource(Math.sign(event.deltaY))} onscroll={sourceScrolled} oncopy={copySource} onpointerup={captureSourceSelection} onkeyup={captureSourceSelection}>
            <pre><code>{#each rendered as { chunk, groups } (chunk.start)}<span class="chunk-start" data-byte={chunk.start} aria-hidden="true"></span>{#key chunk}<span data-source-chunk={chunk.start}>{@render chunkText(chunk, groups)}</span>{/key}{/each}</code></pre>
          </div>
        {:else}
          <div class="empty" role="status"><span class="busy">Reading source…</span></div>
        {/if}
      </section>
    {/if}

    {@render divider()}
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
            <button type="button" onclick={showDiagnostic}>Show in Source</button>
          </div>
        {:else if page}
          <nav class="page-nav" aria-label="Current branch">
            {#if page.parent !== null}
              <button type="button" disabled={Boolean(parentUnavailable())} onclick={goToParent}>Parent</button>
            {/if}
            <button type="button" class="branch-name" aria-label={format === 'xml' ? page.scope.path : undefined} class:matched={selectedNode === page.scope.id || match?.node === page.scope.id || isShown(page.scope)}
              title={format === 'xml' ? page.scope.path : `Show ${page.scope.label || 'empty key'} in Source`} disabled={Boolean(branchUnavailable())} onclick={showBranch}>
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
          <Breadcrumbs items={breadcrumbs} {format} navigate={goToAncestor} />
          <!-- svelte-ignore a11y_no_noninteractive_tabindex (Keyboard users need to scroll the Structure viewport.) -->
          <div role="region" aria-label="Structure rows" bind:this={structure} bind:clientHeight={structureHeight} class="tree-scroll virtual-scroll"
            aria-busy={paging} tabindex="0" onscroll={() => { if (!paging) { refreshRows(); remember('scrollRow', rows.top); } }}>
              {#if page.rows.length === 0}
                <div class="leaf-value"><code>{page.scope.preview}</code></div>
              {:else}
                <div aria-hidden="true" style:height={rows.before + 'px'}></div>
                {#each rows.rows as row, i (rows.first + i)}
                  {#if row}
                  {@const marked = selectedNode === row.id || match?.node === row.id || isShown(row)}
                  {@const label = row.label || 'empty key'}
                  <div class="large-row" class:matched={marked} data-node={row.id} aria-current={marked ? 'true' : undefined}>
                    {#if row.children > 0}
                      <button type="button" class="branch" title={`Open children of ${label}`} aria-label={`Open children of ${label}`} disabled={paging}
                        onclick={() => browse(row.id, 0, row)}>›</button>
                    {:else}
                      <span class="leaf" aria-hidden="true">·</span>
                    {/if}
                    <button type="button" class="row-reveal" title={row.path ?? `Show ${label} in Source`} disabled={paging} onclick={() => showRow(row)}>
                      <span class="node-label">{row.label || '""'}</span>
                      <span class={`node-value ${row.kind}`}>{row.preview}</span>
                      {#if row.duplicate}<span class="duplicate">duplicate</span>{/if}
                    </button>
                    {#if !diskStructure && (row.kind === 'array' || row.records != null)}
                      <button type="button" class="icon-button" aria-label={`Open records table for ${label}`} title={`Open records table for ${label}`} onclick={() => records(row.records ?? row.id)}>
                        <span class="table-icon" aria-hidden="true"></span>
                      </button>
                    {/if}
                  </div>
                  {:else}<div class="large-row" aria-hidden="true"></div>{/if}
                {/each}
                <div aria-hidden="true" style:height={rows.after + 'px'}></div>
              {/if}
          </div>
          {#if page.scope.children > 0}
            <nav class="page-nav" aria-label="Structure navigation">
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
{/snippet}
</Workbench>

<style>
  .large-source { flex: 1; min-height: 0; margin: 0; padding: 12px 16px; overflow: auto; white-space: pre-wrap; overflow-wrap: anywhere; font: 13px/1.72 var(--mono); cursor: text; -webkit-user-select: text; user-select: text; }
  .large-source pre { position: relative; margin: 0; padding-left: calc(8ch + 1rem); font: inherit; white-space: inherit; overflow-wrap: inherit; }
  .source-gutter { position: absolute; left: 0; width: calc(8ch + .5rem); display: inline-flex; justify-content: flex-end; align-items: center; height: 1.72em; color: var(--muted); user-select: none; -webkit-user-select: none; }
  .source-line-number { position: absolute; right: 1.5rem; }
  .source-line-number::before { content: attr(data-line); }
  .source-gutter .secondary-fold { position: absolute; right: 0; opacity: 0; pointer-events: none; }
  .source-gutter .secondary-fold:focus { opacity: 1; background: var(--source); }
  .source-placeholder { color: var(--muted); padding: 0 .2em; }
  .chunk-start { display: inline-block; width: 0; }
  mark { background: var(--source-match); color: inherit; }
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
  .large-row { position: relative; height: 36px; }
  .matched { background: var(--selection); }
  .row-reveal { display: flex; align-items: center; flex: 1; gap: 8px; min-width: 0; border: 0; padding: 0; white-space: nowrap; }
  .row-reveal:not(:disabled):hover { background: transparent; }
  .row-reveal::after { content: ''; position: absolute; inset: 0; }
  .large-row > :is(.branch, .icon-button) { position: relative; z-index: 1; flex: none; }
</style>
