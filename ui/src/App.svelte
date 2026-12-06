<script lang="ts">
  import { onMount, tick } from 'svelte';
  import { invoke } from '@tauri-apps/api/core';
  import { getCurrentWindow } from '@tauri-apps/api/window';
  import { SvelteMap, SvelteSet } from 'svelte/reactivity';
  import Source from './Source.svelte';
  import Tree from './Tree.svelte';
  import Large from './Large.svelte';
  import { pointer, type Node } from './tree';

  type View = 'source' | 'split' | 'tree';
  type LargeFile = { bytes: number };
  type Tab = { id: number; title: string; source: string; view: View; expanded: number[]; selected: number | null; cursor: number; large?: LargeFile | null; scope?: number; page?: number };
  type Workspace = { activeId: number; tabs: Tab[] };
  type Inspection = { nodes: Node[] } | { diagnostic: { message: string; offset: number } };
  type OpenedFile = { title: string; source: string; large: LargeFile | null };

  const maxBytes = 1024 * 1024;
  const maxPasteBytes = 16 * maxBytes;
  const panes = [{ view: 'source', label: 'Source' }, { view: 'tree', label: 'Structure' }] as const;
  const example = `{
  "request": {
    "id": 9007199254740993,
    "method": "GET",
    "path": "/api/orders"
  },
  "status": 503,
  "retryable": true,
  "items": [
    { "id": "ord_129", "state": "pending" },
    { "id": "ord_130", "state": "queued" }
  ],
  "error": {
    "code": "UPSTREAM_TIMEOUT",
    "message": "The upstream service did not respond."
  }
}`;

  let nextId = 1;
  function draft(title = 'Untitled', source = ''): Tab {
    return { id: nextId++, title, source, view: 'split', expanded: [0], selected: null, cursor: 0 };
  }

  let tabs = $state<Tab[]>([draft()]);
  let activeId = $state(1);
  const active = $derived(tabs.find((tab) => tab.id === activeId)!);
  let ready = $state(false);
  let recoveryError = $state(false);
  let status = $state('Restoring session…');
  let error = $state('');
  let editor = $state<Source>();
  let dragging = $state(false);
  let opening = $state(false);
  let exporting = $state(false);
  let formatting = $state<number | null>(null);
  let closeFailed = $state(false);
  let closing = false;

  const inspections = new SvelteMap<number, { source: string; result: Inspection }>();
  const largeLoads = new Map<number, Promise<void>>();
  const largeReady = new SvelteSet<number>();
  const inspected = $derived(inspections.get(active.id));
  const result = $derived(inspected?.source === active.source ? inspected.result : undefined);
  const nodes = $derived(result && 'nodes' in result ? result.nodes : []);
  const diagnostic = $derived(result && 'diagnostic' in result ? result.diagnostic : undefined);
  const selected = $derived(nodes[active.selected ?? 0]);
  const path = $derived(selected ? pointer(nodes, active.selected ?? 0) : null);

  let parsing = false;
  let queued: { id: number; source: string } | undefined;
  async function parseLatest() {
    if (parsing) return;
    parsing = true;
    try {
      while (queued) {
        const job = queued;
        queued = undefined;
        try {
          const result = await invoke<Inspection>('inspect', { source: job.source });
          if (tabs.some((tab) => tab.id === job.id && tab.source === job.source)) {
            inspections.set(job.id, { source: job.source, result });
          }
        } catch {
          if (tabs.some((tab) => tab.id === job.id && tab.source === job.source)) {
            inspections.set(job.id, { source: job.source, result: { diagnostic: { message: 'Inspection could not finish.', offset: 0 } } });
          }
        }
      }
    } finally {
      parsing = false;
    }
  }

  $effect(() => {
    const { id, source } = active;
    if (!ready || !source.trim() || result) return;
    const timer = setTimeout(() => {
      queued = { id, source };
      void parseLatest();
    }, 135);
    return () => clearTimeout(timer);
  });

  let revision = 0;
  let savedRevision = 0;
  let saveTimer: ReturnType<typeof setTimeout> | undefined;
  let saving: Promise<void> | undefined;

  function changed() {
    status = recoveryError ? 'Autosave paused' : 'Saving…';
    revision += 1;
    clearTimeout(saveTimer);
    if (!recoveryError) saveTimer = setTimeout(() => void save().catch(() => {}), 450);
  }

  async function save() {
    if (recoveryError) throw new Error('Restore failed. Export your drafts before quitting.');
    while (savedRevision !== revision) {
      if (!saving) {
        const current = revision;
        const workspace = $state.snapshot({ activeId, tabs });
        saving = invoke('save_session', { workspace })
          .then(() => {
            savedRevision = current;
            if (savedRevision === revision) status = 'Saved locally';
          })
          .catch((reason: unknown) => {
            status = 'Save failed';
            error = String(reason);
            throw reason;
          })
          .finally(() => { saving = undefined; });
      }
      await saving;
    }
  }

  onMount(() => {
    const window = getCurrentWindow();
    const unlisten = window.onCloseRequested(async (event) => {
      event.preventDefault();
      if (closing) return;
      closing = true;
      try {
        clearTimeout(saveTimer);
        if (ready && revision !== savedRevision) await save();
        await window.destroy();
      } catch (reason) {
        error = String(reason);
        closing = false;
        closeFailed = true;
      }
    });
    void invoke<Workspace | null>('load_session').then((workspace) => {
      if (workspace?.tabs.length) {
        tabs = workspace.tabs;
        activeId = tabs.some((tab) => tab.id === workspace.activeId) ? workspace.activeId : tabs[0].id;
        nextId = Math.max(...tabs.map((tab) => tab.id)) + 1;
      }
      status = workspace ? 'Saved locally' : 'Local workspace';
    }).catch((reason: unknown) => {
      recoveryError = true;
      status = 'Autosave paused';
      error = String(reason);
    }).finally(async () => {
      ready = true;
      await tick();
      if (!active.source) editor?.focus();
    });
    return () => {
      clearTimeout(saveTimer);
      void unlisten.then((cleanup) => cleanup()).catch(() => {});
    };
  });

  function addTab(title?: string, source?: string, activate = true) {
    if (!ready) return;
    if (tabs.length >= 12) {
      error = 'Close a tab before opening another. This preview supports up to 12 tabs.';
      return;
    }
    const tab = draft(title, source);
    insertTab(tab, activate);
    if (!source) void tick().then(() => { if (activeId === tab.id) editor?.focus(); });
  }

  function insertTab(tab: Tab, activate: boolean) {
    tabs.push(tab);
    if (tab.large) largeReady.add(tab.id);
    if (activate) activeId = tab.id;
    changed();
  }

  function loadLarge(id: number) {
    const existing = largeLoads.get(id);
    if (existing) return existing;
    const load = invoke<void>('restore_large', { id }).then(() => {
      if (tabs.some((tab) => tab.id === id)) largeReady.add(id);
    }).finally(() => {
      largeLoads.delete(id);
      if (!tabs.some((tab) => tab.id === id)) void invoke('close_large', { id }).catch(() => {});
    });
    largeLoads.set(id, load);
    return load;
  }

  function switchTab(id: number) {
    if (id === activeId) return;
    activeId = id;
    changed();
  }

  function closeTab(id: number) {
    const index = tabs.findIndex((tab) => tab.id === id);
    if (index === -1) return;
    const [tab] = tabs.splice(index, 1);
    if (tab.large) {
      largeReady.delete(id);
      void invoke('close_large', { id }).catch(() => {});
    }
    inspections.delete(id);
    if (tabs.length === 0) tabs.push(draft());
    if (id === activeId) activeId = tabs[Math.min(index, tabs.length - 1)].id;
    changed();
  }

  function edit(source: string) {
    if (active.source === source) return;
    active.source = source;
    active.selected = null;
    active.expanded = [0];
    changed();
  }

  function bytesFit(source: string): boolean {
    if (source.length <= maxBytes / 3 || (source.length <= maxBytes && new TextEncoder().encode(source).length <= maxBytes)) return true;
    error = 'Editing supports up to 1 MiB. Paste a large payload into a separate read-only tab or use Open file.';
    return false;
  }

  async function openDocument(load: (id: number) => Promise<OpenedFile | null>) {
    if (opening || !ready) return;
    if (tabs.length >= 12) {
      error = 'Close a tab before opening another. This preview supports up to 12 tabs.';
      return;
    }
    opening = true;
    error = '';
    const requestedFrom = activeId;
    const id = nextId++;
    try {
      const file = await load(id);
      if (!file) return;
      if (tabs.length >= 12) {
        if (file.large) await invoke('close_large', { id });
        error = 'Close a tab before opening another. This preview supports up to 12 tabs.';
        return;
      }
      insertTab({
        ...file, id, view: file.large ? 'tree' : 'split', expanded: [0], selected: null, cursor: 0
      }, activeId === requestedFrom);
    } catch (reason) {
      error = String(reason);
    } finally {
      opening = false;
    }
  }

  function openFile() {
    return openDocument((id) => invoke('open_file', { id }));
  }

  function pasteLarge(event: ClipboardEvent) {
    if (!(event.target instanceof Element) || !event.target.closest('.source-editor')) return;
    const source = event.clipboardData?.getData('text/plain') ?? '';
    if (source.length <= maxBytes / 3) return;
    const bytes = source.length > maxPasteBytes ? source.length : new TextEncoder().encode(source).length;
    if (bytes <= maxBytes) return;
    event.preventDefault();
    event.stopPropagation();
    if (bytes > maxPasteBytes) {
      error = 'Use Open file for JSON larger than 16 MiB.';
      return;
    }
    void openDocument((id) => invoke('paste_large', { id, title: 'Pasted JSON', source }));
  }

  async function importFile(file?: File) {
    if (!file || !ready) return;
    if (file.size > maxPasteBytes) {
      error = 'Use Open file for JSON larger than 16 MiB.';
      return;
    }
    await openDocument(async (id) => {
      let source: string;
      try {
        source = new TextDecoder('utf-8', { fatal: true, ignoreBOM: true }).decode(await file.arrayBuffer());
      } catch {
        throw new Error('Could not read the file as UTF-8.');
      }
      if (file.size > maxBytes) {
        return invoke('paste_large', { id, title: file.name, source });
      }
      return { title: file.name, source, large: null };
    });
  }

  function changeView(view: View) {
    if (active.view === view) return;
    active.view = view;
    changed();
  }

  function togglePane(pane: 'source' | 'tree') {
    if (active.view === pane) return;
    const other = pane === 'source' ? 'tree' : 'source';
    changeView(active.view === 'split' ? other : 'split');
  }

  function selectNode(index: number) {
    if (active.selected === index) return;
    active.selected = index;
    changed();
  }

  function toggleNode(index: number) {
    active.expanded = active.expanded.includes(index) ? active.expanded.filter((id) => id !== index) : [...active.expanded, index];
    changed();
  }

  async function jump(start: number, end = start) {
    if (active.view === 'tree') changeView('split');
    await tick();
    editor?.jump(start, end);
  }

  async function exportDraft() {
    if (exporting || formatting !== null || !active.source) return;
    exporting = true;
    const title = active.title.endsWith('.json') ? active.title : `${active.title}.json`;
    try { await invoke('export_draft', { title, source: active.source }); }
    catch (reason) { error = String(reason); }
    finally { exporting = false; }
  }

  async function formatDocument() {
    const { id, source, large, title } = active;
    if (formatting !== null || exporting || (large ? !largeReady.has(id) : !source.trim())) return;
    formatting = id;
    error = '';
    try {
      if (large) {
        await invoke('export_formatted', { id, title: `${title.replace(/\.(?:geo)?json$/i, '')}-formatted.json` });
      } else {
        const formatted = await invoke<string>('format_draft', { source });
        if (active.id === id && active.source === source && formatted !== source) {
          editor?.replaceSource(formatted);
          if (active.view === 'tree') changeView('split');
          await tick();
          if (active.id === id) editor?.focus();
        }
      }
    } catch (reason) {
      if (large || (active.id === id && active.source === source)) error = String(reason);
    } finally {
      formatting = null;
    }
  }

  async function copy(text: string) {
    try { await navigator.clipboard.writeText(text); }
    catch { error = 'Clipboard access failed.'; }
  }

  function shortcuts(event: KeyboardEvent) {
    if (!(event.metaKey || event.ctrlKey) || event.altKey) return;
    switch (event.key.toLowerCase()) {
      case 'o': void openFile(); break;
      case 't': addTab(); break;
      case 's': if (active.source) exportDraft(); break;
      default: return;
    }
    event.preventDefault();
  }
</script>

<svelte:window onkeydown={shortcuts} onpastecapture={pasteLarge}
  ondragover={(event) => { if (event.dataTransfer?.types.includes('Files')) { event.preventDefault(); dragging = true; } }}
  ondragleave={(event) => { if (!event.relatedTarget) dragging = false; }}
  ondrop={(event) => { event.preventDefault(); dragging = false; void importFile(event.dataTransfer?.files[0]); }} />

<header class="topbar">
  <div class="brand"><span class="mark" aria-hidden="true">&#123; &#125;</span><strong>JSON Workbench</strong></div>
  <div class="actions">
    <button type="button" disabled={!ready || opening} onclick={openFile}><span class:busy={opening}>{opening ? 'Opening…' : 'Open file'}</span><span class="shortcut">⌘ O</span></button>
    <button type="button" disabled={!ready} onclick={() => addTab()}>New tab<span class="shortcut">⌘ T</span></button>
  </div>
</header>

<div class="document-bar">
  <nav class="tabs" aria-label="Open documents">
    {#each tabs as tab (tab.id)}
      <div class="document-tab" class:current={activeId === tab.id}>
        <button type="button" class="tab-label" title={tab.title} aria-current={activeId === tab.id ? 'page' : undefined}
          onclick={() => switchTab(tab.id)} disabled={!ready}><span aria-hidden="true">&#123;&#125;</span>{tab.title}</button>
        <button type="button" class="close" aria-label={`Close ${tab.title}`} onclick={() => closeTab(tab.id)} disabled={!ready}>×</button>
      </div>
    {/each}
  </nav>

  <div class="document-tools">
    <div class="actions">
      {#if active.large}
        <span class="read-only">Read-only · {(active.large.bytes / (1024 * 1024)).toFixed(1)} MiB</span>
        <button type="button" disabled={!largeReady.has(active.id) || formatting !== null} onclick={formatDocument}>
          <span class:busy={formatting === active.id}>{formatting === active.id ? 'Saving formatted copy…' : 'Save formatted copy'}</span>
        </button>
      {:else}
        <button type="button" disabled={!ready || !active.source.trim() || exporting || formatting !== null} onclick={formatDocument}>
          <span class:busy={formatting === active.id}>{formatting === active.id ? 'Formatting…' : 'Format JSON'}</span>
        </button>
        <button type="button" disabled={!ready || !active.source || exporting || formatting !== null} onclick={exportDraft}>Export JSON</button>
      {/if}
    </div>
    <div class="pane-toggles" role="group" aria-label="Visible panes">
      {#each panes as pane}
        {@const onlyPane = active.view === pane.view}
        <button type="button" aria-label={`${pane.label} pane`} aria-pressed={onlyPane || active.view === 'split'}
          aria-disabled={onlyPane} disabled={!ready}
          title={onlyPane ? `${pane.label} is the only visible pane` : `${active.view === 'split' ? 'Hide' : 'Show'} ${pane.label.toLowerCase()}`}
          onclick={() => togglePane(pane.view)}>
          <span class={`pane-icon ${pane.view}-icon`} aria-hidden="true"></span>
        </button>
      {/each}
    </div>
  </div>
</div>

{#if error}
  <div class="notice" role="alert"><span>{error}</span>
    {#if status === 'Save failed'}<button type="button" onclick={() => void save().catch(() => {})}>Retry save</button>{/if}
    {#if closeFailed}
      <button type="button" onclick={() => getCurrentWindow().destroy()}>Quit without saving</button>
    {/if}
    <button type="button" aria-label="Dismiss message" onclick={() => { error = ''; closeFailed = false; }}>×</button>
  </div>
{/if}

{#if active.large}
  {#key active.id}
    <Large id={active.id} bytes={active.large.bytes} view={active.view} scope={active.scope ?? 0} offset={active.page ?? 0}
      position={active.cursor} ready={loadLarge}
      browse={(scope, offset) => { active.scope = scope; active.page = offset; changed(); }}
      locate={(position) => { active.cursor = position; changed(); }}
      jump={(position) => { active.cursor = position; if (active.view === 'tree') changeView('split'); else changed(); }} />
  {/key}
{:else}
<main class="workbench" class:split={active.view === 'split'}>
  <section class="pane source-pane" class:hidden={active.view === 'tree'} aria-label="Source">
    <div class="pane-head"><h2>Source</h2><span>UTF-8</span></div>
    {#if ready}
      {#key active.id}
        <Source bind:this={editor} source={active.source} cursor={active.cursor} onEdit={edit} canEdit={bytesFit} {maxBytes}
          onMove={(cursor) => { if (cursor !== active.cursor) { active.cursor = cursor; changed(); } }} />
      {/key}
    {/if}
    {#if diagnostic}<button type="button" class="diagnostic" onclick={() => jump(diagnostic.offset)}>{diagnostic.message}</button>{/if}
  </section>

  {#if active.view !== 'source'}
    <section class="pane structure-pane" aria-label="Structure">
      <div class="pane-head"><h2>Structure</h2>{#if nodes.length}<span>{nodes.length.toLocaleString()} values</span>{/if}</div>
      {#if nodes.length}
        {#key active.id}
          <Tree {nodes} expanded={active.expanded} selected={active.selected} choose={selectNode} toggle={toggleNode} />
        {/key}
        {#if selected}
          <div class="inspector">
            <div><h2>Selected value</h2><span class={`type ${selected.kind}`}>{selected.kind}</span></div>
            <code title={path ?? 'Duplicate keys make this pointer ambiguous'}>{path === null ? 'Ambiguous pointer' : path || '(root)'}</code>
            <div class="inspector-actions">
              <button type="button" onclick={() => jump(selected.start, selected.end)}>Show in source</button>
              <button type="button" disabled={path === null} onclick={() => copy(path ?? '')}>Copy pointer</button>
              <button type="button" onclick={() => copy(active.source.slice(selected.start, selected.end))}>Copy value</button>
            </div>
          </div>
        {/if}
      {:else if diagnostic}
        <div class="empty"><p>Structure unavailable</p><button type="button" onclick={() => jump(diagnostic.offset)}>Show diagnostic</button></div>
      {:else if ready && !active.source.trim()}
        <div class="empty"><span class="empty-braces" aria-hidden="true">&#123; &#125;</span><p>Paste or open JSON</p>
          <button type="button" onclick={() => addTab('Example.json', example)}>Try an example</button></div>
      {:else if ready}
        <div class="empty" role="status"><span class="busy">Reading JSON…</span></div>
      {/if}
    </section>
  {/if}
</main>
{/if}

<footer><span class="save-status" class:busy={!ready} role="status">{opening ? 'Opening JSON…' : status}</span><span>{diagnostic ? 'Invalid or unsupported JSON' : nodes.length ? 'Valid JSON' : 'JSON'}</span></footer>
{#if dragging}<div class="drop-zone" aria-hidden="true">Drop a JSON file</div>{/if}
