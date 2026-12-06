<script lang="ts">
  import { onMount, tick, untrack } from 'svelte';
  import { invoke } from '@tauri-apps/api/core';
  import { getCurrentWindow } from '@tauri-apps/api/window';
  import { SvelteMap, SvelteSet } from 'svelte/reactivity';
  import Source from './Source.svelte';
  import Tree from './Tree.svelte';
  import Large from './Large.svelte';
  import type { ObjectFold } from './source-page';
  import Palette from './Palette.svelte';
  import Find, { type FindOptions, type FindTarget } from './Find.svelte';
  import Records, { parseField, type TableState } from './Records.svelte';
  import type { Command } from './commands';
  import { pointer, type Node } from './tree';

  type View = 'source' | 'split' | 'tree';
  type LargeFile = { bytes: number };
  type Tab = { id: number; title: string; source: string; privateTab?: boolean; view: View; expanded: number[]; selected: number | null; cursor: number; large?: LargeFile | null; scope?: number; page?: number; scrollRow?: number; scrollByte?: number; find?: FindOptions; table?: TableState };
  type Workspace = { activeId: number; tabs: Tab[] };
  type Inspection = { nodes: Node[] } | { diagnostic: { message: string; offset: number } };
  type OpenedFile = { title: string; source: string; large: LargeFile | null; disk_only?: boolean };

  const maxBytes = 1024 * 1024;
  const maxPasteBytes = 16 * maxBytes;
  const panes = [{ view: 'source', label: 'JSON' }, { view: 'tree', label: 'Structure' }] as const;
  const appearances = ['system', 'light', 'dark'] as const;
  type Appearance = (typeof appearances)[number];
  const appearanceKey = 'muvuel.appearance';
  const mac = /Mac/.test(navigator.platform);
  const mod = mac ? '⌘' : 'Ctrl+';
  const paletteShortcut = mac ? '⌘⇧P' : 'Ctrl+Shift+P';
  const privateShortcut = mac ? '⌘⇧T' : 'Ctrl+Shift+T';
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
  let appearance = $state(readAppearance());
  let activeId = $state(1);
  let normalActiveId = 1;
  const active = $derived(tabs.find((tab) => tab.id === activeId)!);
  let ready = $state(false);
  let recoveryError = $state(false);
  let status = $state('Restoring session…');
  let error = $state('');
  let editor = $state<Source>();
  let tree = $state<Tree>();
  let largeView = $state<Large>();
  let find = $state<Find>();
  let records = $state<Records>();
  let workbenchHeight = $state(0);
  let highlight = $state<{ id: number; start: number; end: number }>();
  let sourceJump = $state(0);
  let foundNode = $state.raw<{ id: number; target: FindTarget }>();
  const selectedMatch = $derived(foundNode?.id === activeId ? foundNode.target : undefined);
  let documents = $state<HTMLElement>();
  let palette: Palette;
  let dragging = $state(false);
  let opening = $state(false);
  let exporting = $state(false);
  let formatting = $state<number | null>(null);
  let closeFailed = $state(false);
  let closing = false;

  function readAppearance(): Appearance {
    try {
      const saved = localStorage.getItem(appearanceKey);
      if (saved === 'light' || saved === 'dark') return saved;
    } catch { /* Use the system preference when storage is unavailable. */ }
    return 'system';
  }

  $effect(() => {
    const preference = appearance;
    const scheme = matchMedia('(prefers-color-scheme: dark)');
    const apply = () => {
      document.documentElement.dataset.theme = preference === 'system' ? (scheme.matches ? 'dark' : 'light') : preference;
    };
    apply();
    try { localStorage.setItem(appearanceKey, preference); }
    catch { /* The theme still applies for this window. */ }
    if (preference === 'system') {
      scheme.addEventListener('change', apply);
      return () => scheme.removeEventListener('change', apply);
    }
  });

  $effect(() => {
    const id = activeId;
    const list = documents;
    if (!ready || !list) return;
    const frame = requestAnimationFrame(() => {
      list.querySelector(`[data-tab="${id}"]`)?.scrollIntoView({ block: 'nearest', inline: 'nearest' });
    });
    return () => cancelAnimationFrame(frame);
  });

  const inspections = new SvelteMap<number, { source: string; result: Inspection }>();
  const largeLoads = new Map<number, Promise<void>>();
  const largeReady = new SvelteSet<number>();
  const textOnly = new SvelteSet<number>();
  const diskOnly = $derived(textOnly.has(activeId));
  const formattedPreviews = new SvelteSet<number>();
  const preparingPreviews = new SvelteSet<number>();
  const sourceFolds = new Map<number, { editor: { from: number; to: number }[]; raw: ObjectFold[]; preview: ObjectFold[] }>();
  function foldsFor(id: number) {
    let folds = sourceFolds.get(id);
    if (!folds) {
      folds = { editor: [], raw: [], preview: [] };
      sourceFolds.set(id, folds);
    }
    return folds;
  }
  const inspected = $derived(inspections.get(active.id));
  const result = $derived(inspected?.source === active.source ? inspected.result : undefined);
  const nodes = $derived(result && 'nodes' in result ? result.nodes : []);
  const diagnostic = $derived(result && 'diagnostic' in result ? result.diagnostic : undefined);
  const selected = $derived(nodes[active.selected ?? 0]);
  const path = $derived(selected ? pointer(nodes, active.selected ?? 0) : null);
  const hasDraftText = $derived(!active.large && Boolean(active.source.trim()));

  $effect(() => {
    const match = selectedMatch;
    const structure = nodes;
    if (active.large || !match || !structure[match.node]) return;
    untrack(() => {
      const expanded = new Set(active.expanded);
      for (let parent = structure[match.node].parent; parent !== null; parent = structure[parent].parent) {
        expanded.add(parent);
      }
      if (active.selected !== match.node || expanded.size !== active.expanded.length) {
        active.selected = match.node;
        active.expanded = [...expanded];
        changed();
      }
      void tick().then(() => { if (selectedMatch === match) tree?.reveal(match.node); });
    });
  });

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
  let sessionRevision = 0;
  let savedRevision = 0;
  let saveTimer: ReturnType<typeof setTimeout> | undefined;
  let saving: Promise<void> | undefined;

  function changed(persist = !active.privateTab) {
    revision += 1;
    if (!persist) return;
    sessionRevision += 1;
    status = recoveryError ? 'Autosave paused' : 'Saving…';
    clearTimeout(saveTimer);
    if (!recoveryError) saveTimer = setTimeout(() => void save().catch(() => {}), 450);
  }

  async function save() {
    if (recoveryError) throw new Error('Restore failed. Export your drafts before quitting.');
    while (savedRevision !== sessionRevision) {
      if (!saving) {
        const current = sessionRevision;
        const normalTabs = tabs.filter(tab => !tab.privateTab);
        const restoreId = normalTabs.find(tab => tab.id === normalActiveId)?.id ?? normalTabs[0]?.id ?? 0;
        const workspace = $state.snapshot({ activeId: restoreId, tabs: normalTabs });
        saving = invoke('save_session', { workspace })
          .then(() => {
            savedRevision = current;
            if (savedRevision === sessionRevision) status = 'Saved locally';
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
        if (ready && sessionRevision !== savedRevision) await save();
        await window.destroy();
      } catch (reason) {
        error = String(reason);
        closing = false;
        closeFailed = true;
      }
    });
    const unlistenDrop = window.onDragDropEvent(({ payload }) => {
      if (payload.type === 'enter') dragging = Boolean(payload.paths.length);
      if (payload.type === 'leave' || payload.type === 'drop') dragging = false;
      if (payload.type === 'drop' && payload.paths[0]) void openFile(payload.paths[0]);
    });
    void invoke<Workspace | null>('load_session').then((workspace) => {
      if (workspace?.tabs.length) {
        tabs = workspace.tabs;
        activeId = tabs.some((tab) => tab.id === workspace.activeId) ? workspace.activeId : tabs[0].id;
        normalActiveId = activeId;
        nextId = Math.max(...tabs.map((tab) => tab.id)) + 1;
      }
      status = workspace ? 'Saved locally' : 'Normal tabs save on this device';
    }).catch((reason: unknown) => {
      recoveryError = true;
      status = 'Autosave paused';
      error = String(reason);
    }).finally(async () => {
      ready = true;
      await tick();
      if (!active.source && !palette?.isOpen()) editor?.focus();
    });
    return () => {
      clearTimeout(saveTimer);
      void unlisten.then((cleanup) => cleanup()).catch(() => {});
      void unlistenDrop.then((cleanup) => cleanup()).catch(() => {});
    };
  });

  function addTab(title?: string, source?: string, privateTab = false) {
    if (!ready) return;
    if (tabs.length >= 12) {
      error = 'Close a tab before opening another. This preview supports up to 12 tabs.';
      return;
    }
    const tab = draft(title, source);
    if (privateTab) tab.privateTab = true;
    insertTab(tab, true);
    if (!source) void tick().then(() => { if (activeId === tab.id && !palette?.isOpen()) editor?.focus(); });
  }

  function newPrivateTab() { addTab(undefined, undefined, true); }

  function insertTab(tab: Tab, activate: boolean) {
    tabs.push(tab);
    if (tab.large) largeReady.add(tab.id);
    if (activate) activateTab(tab);
    changed(!tab.privateTab);
  }

  function loadLarge(id: number) {
    const existing = largeLoads.get(id);
    if (existing) return existing;
    const load = invoke<boolean>('restore_large', { id }).then((disk) => {
      if (tabs.some((tab) => tab.id === id)) {
        if (disk) textOnly.add(id);
        else textOnly.delete(id);
        largeReady.add(id);
      }
    }).finally(() => {
      largeLoads.delete(id);
      if (!tabs.some((tab) => tab.id === id)) void invoke('close_large', { id }).catch(() => {});
    });
    largeLoads.set(id, load);
    return load;
  }

  function activateTab(tab: Tab) {
    activeId = tab.id;
    if (!tab.privateTab) normalActiveId = tab.id;
  }

  function switchTab(id: number) {
    const tab = tabs.find(item => item.id === id);
    if (!tab || id === activeId) return;
    activateTab(tab);
    changed(!tab.privateTab);
  }

  function closeTab(id: number) {
    const index = tabs.findIndex((tab) => tab.id === id);
    if (index === -1) return;
    const [tab] = tabs.splice(index, 1);
    if (highlight?.id === id) highlight = undefined;
    if (foundNode?.id === id) foundNode = undefined;
    if (tab.large) {
      largeReady.delete(id);
      textOnly.delete(id);
      formattedPreviews.delete(id);
      preparingPreviews.delete(id);
      void invoke('close_large', { id }).catch(() => {});
    }
    inspections.delete(id);
    sourceFolds.delete(id);
    const previousNormal = normalActiveId;
    if (tabs.length === 0) tabs.push(draft());
    if (id === activeId) activateTab(tabs[Math.min(index, tabs.length - 1)]);
    changed(!tab.privateTab || normalActiveId !== previousNormal);
  }

  function edit(source: string) {
    if (active.source === source) return;
    if (selectedMatch) foundNode = undefined;
    active.source = source;
    if (active.table?.open && !active.table.query.path) active.table = { ...active.table, open: false };
    active.selected = null;
    active.expanded = [0];
    changed();
  }

  function bytesFit(source: string): boolean {
    if (source.length <= maxBytes / 3 || (source.length <= maxBytes && new TextEncoder().encode(source).length <= maxBytes)) return true;
    error = 'Editing supports up to 1 MiB. Paste a large payload into a separate read-only tab or use Open file.';
    return false;
  }

  async function openDocument(load: (id: number, privateTab: boolean) => Promise<OpenedFile | null>) {
    if (opening || !ready) return;
    if (tabs.length >= 12) {
      error = 'Close a tab before opening another. This preview supports up to 12 tabs.';
      return;
    }
    opening = true;
    error = '';
    const requestedFrom = activeId;
    const privateTab = Boolean(active.privateTab);
    const id = nextId++;
    try {
      const file = await load(id, privateTab);
      if (!file) return;
      if (tabs.length >= 12) {
        if (file.large) await invoke('close_large', { id });
        error = 'Close a tab before opening another. This preview supports up to 12 tabs.';
        return;
      }
      const { title, source, large, disk_only } = file;
      if (disk_only) textOnly.add(id);
      insertTab({ title, source, large, id, privateTab: privateTab || undefined, view: large ? 'tree' : 'split', expanded: [0], selected: null, cursor: 0 },
        activeId === requestedFrom);
    } catch (reason) {
      error = String(reason);
    } finally {
      opening = false;
    }
  }

  function openFile(path?: string) {
    return openDocument((id) => invoke('open_file', { id, path }));
  }

  function pasteLarge(event: ClipboardEvent) {
    if (!(event.target instanceof Element) || !event.target.closest('.source-editor')) return;
    if (routeLargePaste(event.clipboardData?.getData('text/plain') ?? '')) {
      event.preventDefault();
      event.stopPropagation();
    }
  }

  function routeLargePaste(source: string) {
    if (source.length <= maxBytes / 3) return false;
    const bytes = source.length > maxPasteBytes ? source.length : new TextEncoder().encode(source).length;
    if (bytes <= maxBytes) return false;
    if (bytes > maxPasteBytes) {
      error = 'Use Open file for JSON larger than 16 MiB.';
    } else {
      void openDocument((id, privateTab) => invoke('paste_large', { id, title: 'Pasted JSON', source, privateTab }));
    }
    return true;
  }

  async function pasteDraft() {
    const target = commandContext();
    let source: string;
    try { source = await navigator.clipboard.readText(); }
    catch { error = 'Clipboard access failed. Try pasting with your system shortcut.'; return; }
    if (!source || target !== commandContext() || palette.isOpen()) return;
    if (!routeLargePaste(source)) {
      editor?.paste(source);
      await focusPane('source');
    }
  }

  async function importFile(file?: File) {
    if (!file || !ready) return;
    if (file.size > maxPasteBytes) {
      error = 'Use Open file for JSON larger than 16 MiB.';
      return;
    }
    await openDocument(async (id, privateTab) => {
      let source: string;
      try {
        source = new TextDecoder('utf-8', { fatal: true, ignoreBOM: true }).decode(await file.arrayBuffer());
      } catch {
        throw new Error('Could not read the file as UTF-8.');
      }
      if (file.size > maxBytes) {
        return invoke('paste_large', { id, title: file.name, source, privateTab });
      }
      return { title: file.name, source, large: null };
    });
  }

  function changeView(view: View) {
    if (active.view === view || (diskOnly && view !== 'source')) return;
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
    if (selectedMatch) foundNode = undefined;
    active.selected = index;
    changed();
  }

  function toggleNode(index: number) {
    active.expanded = active.expanded.includes(index) ? active.expanded.filter((id) => id !== index) : [...active.expanded, index];
    changed();
  }

  async function jump(start: number, end = start, focus = true) {
    const id = activeId;
    if (active.view === 'tree') changeView('split');
    await tick();
    if (activeId === id && !palette.isOpen()) editor?.jump(start, end, focus);
  }

  function revealRange(start: number, end: number, focus = true) {
    if (!active.large) return jump(start, end, focus);
    highlight = { id: activeId, start, end };
    sourceJump++;
    active.cursor = start;
    active.scrollByte = undefined;
    if (active.view === 'tree') changeView('split');
    else changed();
  }

  function revealFind([start, end]: [number, number], target?: FindTarget | null) {
    foundNode = target ? { id: activeId, target } : undefined;
    if (target) {
      if (active.large) {
        active.scope = target.scope;
        active.page = target.offset;
        active.scrollRow = undefined;
      }
      changeView('split');
    }
    return revealRange(start, end, false);
  }

  function recordScope() {
    return active.large ? largeView?.recordScope() : selectedMatch?.records ?? (selected?.kind === 'array' ? active.selected ?? 0 : undefined);
  }

  function openRecords(scope = recordScope()) {
    if (scope === undefined) return;
    const targetPath = !active.large && nodes[scope] ? pointer(nodes, scope) : null;
    const arrayPath = targetPath !== null ? parseField(targetPath) : undefined;
    const previous = active.table;
    const same = previous?.query.scope === scope && JSON.stringify(previous.query.path ?? undefined) === JSON.stringify(arrayPath);
    active.table = {
      open: true,
      query: same ? previous.query : { scope, path: arrayPath, filters: [], any: false, columns: [] },
      named: previous?.named ?? [],
    };
    changed();
  }

  async function exportDraft() {
    if (exportDisabled()) return;
    exporting = true;
    const title = active.title.endsWith('.json') ? active.title : `${active.title}.json`;
    try { await invoke('export_draft', { title, source: active.source }); }
    catch (reason) { error = String(reason); }
    finally { exporting = false; }
  }

  async function formatDocument() {
    const { id, source, large, title } = active;
    if (formatDisabled(Boolean(large))) return;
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
          if (active.id === id && !palette.isOpen()) editor?.focus();
        }
      }
    } catch (reason) {
      if (large || (active.id === id && active.source === source)) error = String(reason);
    } finally {
      formatting = null;
    }
  }

  async function toggleFormattedPreview() {
    if (previewDisabled()) return;
    const id = activeId;
    if (formattedPreviews.delete(id)) return;
    preparingPreviews.add(id);
    error = '';
    try {
      await invoke('prepare_format', { id });
      if (!tabs.some((tab) => tab.id === id)) return;
      formattedPreviews.add(id);
      if (activeId === id && active.view === 'tree') changeView('split');
    } catch (reason) {
      if (activeId === id) error = String(reason);
    } finally {
      preparingPreviews.delete(id);
    }
  }

  async function copy(text: string) {
    try { await navigator.clipboard.writeText(text); }
    catch { error = 'Clipboard access failed.'; }
  }

  function showSelected() { if (selected) return jump(selected.entryStart, selected.end); }
  function showNode(index: number) {
    selectNode(index);
    const node = nodes[index];
    return jump(node.entryStart, node.end, false);
  }
  function showDiagnostic() { if (diagnostic) return jump(diagnostic.offset); }
  function copyValue() { if (selected) return copy(active.source.slice(selected.start, selected.end)); }
  function copyPointer() { if (path !== null) return copy(path); }
  function retrySave() { return save().catch(() => {}); }

  async function focusPane(pane: 'source' | 'tree') {
    const id = activeId;
    if (diskOnly && pane === 'tree') return;
    if (active.view !== 'split' && active.view !== pane) changeView('split');
    await tick();
    if (id !== activeId || palette.isOpen()) return;
    if (pane === 'source' && editor) editor.focus();
    else {
      const section = document.querySelector<HTMLElement>(pane === 'source' ? '.source-pane' : '.structure-pane');
      (section?.querySelector<HTMLElement>(pane === 'source' ? '.large-source' : '.tree-scroll') ?? section)?.focus();
    }
  }

  function commandContext() { return `${activeId}:${ready}:${revision}`; }
  const whenReady = () => ready ? undefined : 'Restore is in progress.';
  const canAddTab = () => whenReady() ?? (tabs.length >= 12 ? 'Close a tab before opening another.' : undefined);
  const selectedRequired = () => selected ? undefined : 'Select a value in Structure.';
  const openDisabled = () => canAddTab() ?? (opening ? 'A file is opening.' : undefined);
  const formatDisabled = (large: boolean) => whenReady() ?? (
    Boolean(active.large) !== large ? (large ? 'Choose a read-only file.' : 'An editable draft is required.')
    : exporting || formatting !== null ? 'Another export or format is running.'
    : diskOnly ? 'Formatted copies require Structure.'
    : large ? (largeReady.has(active.id) ? undefined : 'Wait for the file to open.')
    : hasDraftText ? undefined : 'Enter a JSON value first.');
  const exportDisabled = () => whenReady() ?? (exporting || formatting !== null ? 'Another export or format is running.'
    : active.large || !active.source ? 'An editable draft with content is required.' : undefined);
  const previewDisabled = () => whenReady() ?? (!active.large ? 'Choose a read-only file.'
    : diskOnly ? 'Formatted preview requires Structure.'
    : !largeReady.has(activeId) ? 'Wait for the file to open.'
    : preparingPreviews.has(activeId) ? 'Preparing the formatted preview.' : undefined);
  const openExample = () => addTab('Example.json', example, active.privateTab);

  const commands: Command[] = [
    { id: 'open', label: 'Open File…', shortcut: `${mod}O`, disabled: openDisabled, run: () => openFile() },
    { id: 'new-tab', label: 'New Tab', aliases: ['scratch'], shortcut: `${mod}T`, disabled: canAddTab, run: () => addTab() },
    { id: 'new-private-tab', label: 'New Private Tab', shortcut: privateShortcut, privateTarget: true, disabled: canAddTab, run: newPrivateTab },
    { id: 'switch-tab', label: 'Switch Tab…', aliases: ['open tabs', 'go to tab'], disabled: () => whenReady() ?? (tabs.length < 2 ? 'Open another tab first.' : undefined),
      pick: () => tabs.map((tab, index) => ({ id: `tab-${tab.id}`,
        label: (tabs.some((other) => other.id !== tab.id && other.title === tab.title) ? `${tab.title} · Tab ${index + 1}` : tab.title) + (tab.privateTab ? ' · Private' : ''),
        privateTarget: tab.privateTab,
        disabled: () => tabs.some((item) => item.id === tab.id) && activeId !== tab.id ? undefined : 'This tab is already active or unavailable.',
        run: () => { switchTab(tab.id); void focusPane(tab.view === 'tree' ? 'tree' : 'source'); } })) },
    { id: 'close-tab', label: 'Close Current Tab', disabled: whenReady,
      run: () => { closeTab(activeId); void focusPane(active.view === 'tree' ? 'tree' : 'source'); } },
    { id: 'example', label: 'Try an Example', disabled: canAddTab, run: openExample },
    { id: 'find', label: 'Find in Document', aliases: ['search'], shortcut: mod + 'F', disabled: whenReady, run: () => find?.open() },
    { id: 'find-next', label: 'Next Match', disabled: () => find?.matchUnavailable() ?? (find ? undefined : 'Open Find.'), run: () => find?.move(1) },
    { id: 'find-previous', label: 'Previous Match', disabled: () => find?.matchUnavailable() ?? (find ? undefined : 'Open Find.'), run: () => find?.move(-1) },
    { id: 'find-cancel', label: 'Cancel Search', disabled: () => find?.cancelUnavailable() ?? (find ? undefined : 'Open Find.'), run: () => find?.cancel() },
    { id: 'open-records', label: 'Open Records Table', aliases: ['array table', 'rows'], disabled: () => whenReady() ??
      (recordScope() === undefined ? 'Select an array of objects in Structure.' : undefined), run: () => openRecords() },
    { id: 'add-filter', label: 'Add Filter', disabled: () => records?.unavailable(), run: () => records?.focusFilter() },
    { id: 'sort-by', label: 'Sort By', disabled: () => records?.unavailable(), run: () => records?.focusSort() },
    { id: 'reset-filters', label: 'Reset Filters', disabled: () => records?.unavailable() ??
      (!active.table?.query.filters.length ? 'There are no active filters.' : undefined), run: () => records?.resetFilters() },
    { id: 'copy-rows', label: 'Copy Matching Rows', disabled: () => records?.exportUnavailable(), run: () => records?.send('copy') },
    { id: 'export-rows', label: 'Export Matching Rows', disabled: () => records?.exportUnavailable(), run: () => records?.send('export') },
    { id: 'format', label: 'Format JSON', aliases: ['pretty print', 'pretty', 'indent'], disabled: () => formatDisabled(false), run: formatDocument },
    { id: 'formatted-preview', label: 'Toggle Formatted Preview', aliases: ['format read-only', 'preview formatted', 'show original'], disabled: previewDisabled, run: toggleFormattedPreview },
    { id: 'formatted-copy', label: 'Save Formatted Copy…', disabled: () => formatDisabled(true), run: formatDocument },
    { id: 'export', label: 'Export JSON…', aliases: ['save as'], shortcut: `${mod}S`, disabled: exportDisabled, run: exportDraft },
    { id: 'paste', label: 'Paste JSON', shortcut: `${mod}V`, disabled: () => whenReady() ?? (!editor || active.large || !navigator.clipboard?.readText
      ? 'Use your system paste shortcut in an editable draft.' : undefined), run: pasteDraft },
    ...(['undo', 'redo'] as const).map((direction) => ({ id: direction, label: direction === 'undo' ? 'Undo Edit' : 'Redo Edit',
      shortcut: direction === 'undo' ? `${mod}Z` : mac ? '⌘⇧Z' : 'Ctrl+Y', disabled: () => editor?.hasHistory(direction) ? undefined : `No edits to ${direction}.`,
      run: () => { editor?.applyHistory(direction); void focusPane('source'); } })),
    ...panes.flatMap(({ view, label }) => [
      { id: `focus-${view}`, label: `Focus ${label}`, aliases: view === 'tree' ? ['focus tree'] : ['focus editor', 'focus source'], disabled: () => whenReady() ?? (diskOnly && view === 'tree' ? 'Only JSON text is available.' : undefined), run: () => focusPane(view) },
      { id: `toggle-${view}`, label: `Toggle ${label} Pane`, aliases: [`show ${label}`, `hide ${label}`,
        ...(view === 'source' ? ['toggle source pane', 'show source', 'hide source'] : [])],
        disabled: () => whenReady() ?? (diskOnly ? 'Only JSON text is available.' : active.view === view ? `${label} is the only visible pane.` : undefined), run: () => togglePane(view) }
    ]),
    { id: 'both-panes', label: 'Show Both Panes', aliases: ['split'], disabled: () => whenReady() ?? (diskOnly ? 'Only JSON text is available.' : active.view === 'split' ? 'Both panes are already visible.' : undefined), run: () => changeView('split') },
    ...appearances.map((mode) => ({ id: `appearance-${mode}`, label: `${mode[0].toUpperCase()}${mode.slice(1)} Appearance`,
      aliases: [`${mode} theme`], disabled: () => appearance === mode ? 'Already selected.' : undefined, run: () => { appearance = mode; } })),
    { id: 'show-source', label: 'Show Selected Value in JSON', aliases: ['jump to source', 'show selected value in source'], disabled: selectedRequired, run: showSelected },
    { id: 'diagnostic', label: 'Show Diagnostic', aliases: ['parse error'], disabled: () => diagnostic ? undefined : 'No draft diagnostic.', run: showDiagnostic },
    { id: 'copy-value', label: 'Copy JSON Value', aliases: ['copy value'], disabled: selectedRequired, run: copyValue },
    { id: 'copy-pointer', label: 'Copy JSON Pointer', aliases: ['copy path'], disabled: () => selectedRequired() ?? (path === null ? 'Duplicate keys make this pointer ambiguous.' : undefined), run: copyPointer },
    ...([true, false]).map((expand) => ({ id: expand ? 'expand' : 'collapse', label: expand ? 'Expand Selected Branch' : 'Collapse Selected Branch',
      disabled: () => !selected?.children ? 'Select a branch in Structure.' : active.expanded.includes(active.selected ?? 0) === expand ? 'The branch is already in that state.' : undefined,
      run: () => { toggleNode(active.selected ?? 0); return focusPane('tree'); } })),
    { id: 'tree-parent', label: 'Go to Parent Value', disabled: () => selected?.parent == null ? 'Select a value with a parent.' : undefined,
      run: async () => { const parent = selected?.parent; const id = activeId; await focusPane('tree'); if (id === activeId && parent != null) tree?.reveal(parent); } },
    { id: 'retry-save', label: 'Retry Session Save', disabled: () => status === 'Save failed' ? undefined : 'There is no failed save to retry.', run: retrySave },
  ];
  const paletteCommands = $derived(largeView ? [...commands, ...largeView.getCommands()] : commands);

  function shortcuts(event: KeyboardEvent) {
    if (!(event.metaKey || event.ctrlKey) || event.altKey || event.defaultPrevented || event.isComposing) return;
    if (event.shiftKey && event.key.toLowerCase() === 'p') {
      event.preventDefault();
      if (!event.repeat) palette.open();
      return;
    }
    if (palette.isOpen()) return;
    switch (event.key.toLowerCase()) {
      case 'o': void openFile(); break;
      case 't': if (event.shiftKey) newPrivateTab(); else addTab(); break;
      case 's': if (active.source) exportDraft(); break;
      case 'f': if (ready) void find?.open(); break;
      default: return;
    }
    event.preventDefault();
  }
</script>

<svelte:window onkeydown={shortcuts} onpastecapture={pasteLarge}
  ondragover={(event) => { if (event.dataTransfer?.types.includes('Files')) { event.preventDefault(); dragging = true; } }}
  ondragleave={(event) => { if (!event.relatedTarget) dragging = false; }}
  ondrop={(event) => { event.preventDefault(); dragging = false; void importFile(event.dataTransfer?.files[0]); }} />

<div class="app-shell">
  <aside class="sidebar" aria-label="Workspace">
    <div class="brand"><span class="mark" aria-hidden="true">&#123;&#125;</span><strong>Muvuel</strong></div>
    <div class="workspace-actions">
      <button class="open-file" type="button" aria-label="Open file" disabled={Boolean(openDisabled())} title={openDisabled() ?? `Open file (${mod}O)`} onclick={() => openFile()}>
        {#if !opening}<span class="folder-icon" aria-hidden="true"></span>{/if}
        <span class:busy={opening}>{opening ? 'Opening…' : 'Open file'}</span><kbd>{mod}O</kbd>
      </button>
      <button class="commands-button" type="button" aria-label="Command Palette" title={`Command Palette (${paletteShortcut})`} onclick={() => palette.open()}>
        <span class="search-icon" aria-hidden="true"></span><span class="commands-label">Commands</span><kbd>{paletteShortcut}</kbd>
      </button>
    </div>
    <div class="documents">
      <div class="documents-head">
        <h2 id="documents-title">Open documents</h2>
        <button type="button" class="new-private-tab" disabled={Boolean(canAddTab())} aria-label="New private tab" title={canAddTab() ?? `New private tab (${privateShortcut})`} onclick={newPrivateTab}>Private</button>
        <button class="icon-button add-tab" type="button" aria-label="New tab" disabled={Boolean(canAddTab())} title={canAddTab() ?? `New tab (${mod}T)`} onclick={() => addTab()}>+</button>
      </div>
      <nav class="tabs" bind:this={documents} aria-labelledby="documents-title">
        {#each tabs as tab (tab.id)}
          <div class="document-tab" class:current={activeId === tab.id} data-tab={tab.id}>
            <button type="button" class="tab-label" title={tab.title} aria-current={activeId === tab.id ? 'page' : undefined}
              onclick={() => switchTab(tab.id)} disabled={!ready}><span class="file-symbol" aria-hidden="true">&#123;&#125;</span><span class="tab-name">{tab.title}</span>{#if tab.privateTab}<span class="private-mark">Private</span>{/if}</button>
            <button type="button" class="icon-button close" aria-label={`Close ${tab.title}`} onclick={() => closeTab(tab.id)} disabled={!ready}>×</button>
          </div>
        {/each}
      </nav>
    </div>
    <label class="appearance"><span>Appearance</span>
      <select bind:value={appearance}>
        <option value="system">System</option>
        <option value="light">Light</option>
        <option value="dark">Dark</option>
      </select>
    </label>
  </aside>

  <div class="workspace">
    <header class="document-bar">
      <div class="document-title">
        <span class="file-symbol" aria-hidden="true">&#123;&#125;</span><h1 title={active.title}>{active.title}</h1>
        {#if active.privateTab}<span class="private-mark">Private</span>{/if}
        {#if active.large}<span class="read-only" title={diskOnly ? 'This file exceeds the available index budget. JSON text and literal Find are available.' : undefined}>{diskOnly ? 'Text only' : 'Read-only'}</span>{/if}
      </div>
      <div class="document-tools">
        <button type="button" aria-label="Find in document" title={'Find in document (' + mod + 'F)'} disabled={!ready}
          onclick={() => find?.open()}><span class="search-icon" aria-hidden="true"></span></button>
        {#if active.large && !diskOnly}
          <button type="button" aria-label="Formatted preview" aria-pressed={formattedPreviews.has(activeId)}
            title={formattedPreviews.has(activeId) ? 'Show original JSON' : 'Preview formatted JSON in memory'}
            disabled={Boolean(previewDisabled())} onclick={toggleFormattedPreview}>
            <span class:busy={preparingPreviews.has(activeId)}>{preparingPreviews.has(activeId) ? 'Preparing…' : formattedPreviews.has(activeId) ? 'Show original' : 'Preview formatted'}</span>
          </button>
          <button type="button" disabled={Boolean(formatDisabled(true))} onclick={formatDocument}>
            <span class:busy={formatting === active.id}>{formatting === active.id ? 'Saving formatted copy…' : 'Save formatted copy'}</span>
          </button>
        {:else if !active.large}
          <button type="button" disabled={Boolean(formatDisabled(false))} onclick={formatDocument}>
            <span class:busy={formatting === active.id}>{formatting === active.id ? 'Formatting…' : 'Format JSON'}</span>
          </button>
          <button type="button" disabled={Boolean(exportDisabled())} onclick={exportDraft}>Export JSON</button>
        {/if}
        {#if !diskOnly}<div class="pane-toggles" role="group" aria-label="Visible panes">
          {#each panes as pane}
            {@const onlyPane = active.view === pane.view}
            <button class="icon-button" type="button" aria-label={`${pane.label} pane`} aria-pressed={onlyPane || active.view === 'split'}
              aria-disabled={onlyPane} disabled={!ready}
              title={onlyPane ? `${pane.label} is the only visible pane` : `${active.view === 'split' ? 'Hide' : 'Show'} ${pane.label}`}
              onclick={() => togglePane(pane.view)}>
              <span class={`pane-icon ${pane.view}-icon`} aria-hidden="true"></span>
            </button>
          {/each}
        </div>{/if}
      </div>
    </header>

    {#if error}
      <div class="notice" role="alert"><span>{error}</span>
        {#if status === 'Save failed'}<button type="button" onclick={retrySave}>Retry save</button>{/if}
        {#if closeFailed}
          <button type="button" onclick={() => getCurrentWindow().destroy()}>Quit without saving</button>
        {/if}
        <button type="button" aria-label="Dismiss message" onclick={() => { error = ''; closeFailed = false; }}>×</button>
      </div>
    {/if}

    {#key active.id}
      <Find bind:this={find} id={active.id} source={active.large ? undefined : active.source} saved={active.find} {diskOnly}
        ready={ready && (!active.large || largeReady.has(active.id))}
        save={(options) => { active.find = options; changed(); }} reveal={revealFind}
        dismiss={() => void focusPane(!diskOnly && active.view === 'tree' ? 'tree' : 'source')} />
    {/key}

    <div class="workbench-area" bind:clientHeight={workbenchHeight}>
    {#if active.large}
      {#key active.id}
        <Large bind:this={largeView} id={active.id} bytes={active.large.bytes} view={diskOnly ? 'source' : active.view} {diskOnly} scope={active.scope ?? 0} offset={active.page ?? 0}
          position={active.cursor} end={highlight?.id === active.id && highlight.start === active.cursor ? highlight.end : undefined} ready={loadLarge}
          match={selectedMatch} formatted={formattedPreviews.has(activeId)} {sourceJump} storedFolds={foldsFor(active.id)}
          browse={(scope, offset) => { foundNode = undefined; active.scope = scope; active.page = offset; active.scrollRow = undefined; changed(); }}
          resume={() => ({ row: active.scrollRow, byte: active.scrollByte })}
          remember={(field, position) => { if (active[field] !== position) { active[field] = position; changed(); } }}
          jump={(start, end, node) => { if (selectedMatch?.node !== node) foundNode = undefined; revealRange(start, end); }}
          records={openRecords} />
      {/key}
    {:else}
    <main class="workbench" class:split={active.view === 'split'}>
      <section class="pane source-pane" class:hidden={active.view === 'tree'} aria-label="JSON" tabindex="-1">
        <div class="pane-head"><h2>JSON</h2><span>UTF-8</span></div>
        {#if ready}
          {#key active.id}
            <Source bind:this={editor} source={active.source} cursor={active.cursor} onEdit={edit} canEdit={bytesFit} {maxBytes}
              folds={foldsFor(active.id).editor} onFolds={(folds) => { foldsFor(active.id).editor = folds; }}
              onMove={(cursor) => { if (cursor !== active.cursor) { active.cursor = cursor; changed(); } }} />
          {/key}
        {/if}
        {#if diagnostic}<button type="button" class="diagnostic" onclick={showDiagnostic}>{diagnostic.message}</button>{/if}
      </section>

      {#if active.view !== 'source'}
        <section class="pane structure-pane" aria-label="Structure" tabindex="-1">
          <div class="pane-head"><h2>Structure</h2>{#if nodes.length}<span>{nodes.length.toLocaleString()} values</span>{/if}</div>
          {#if nodes.length}
            {#key active.id}
              <Tree bind:this={tree} {nodes} expanded={active.expanded} selected={active.selected} choose={selectNode} toggle={toggleNode} showJson={showNode} />
            {/key}
            {#if selected}
              <div class="inspector">
                <div><h2>Selected value</h2><span class={`type ${selected.kind}`}>{selected.kind}</span></div>
                <code title={path ?? 'Duplicate keys make this pointer ambiguous'}>{path === null ? 'Ambiguous pointer' : path || '(root)'}</code>
                <div class="inspector-actions">
                  {#if recordScope() !== undefined}
                    {@const label = recordScope() === (active.selected ?? 0) ? 'Open records table' : 'Open containing records table'}
                    <button type="button" class="icon-button" aria-label={label} title={label} onclick={() => openRecords()}>
                      <span class="table-icon" aria-hidden="true"></span>
                    </button>
                  {/if}
                  <button type="button" disabled={path === null} onclick={copyPointer}>Copy pointer</button>
                  <button type="button" onclick={copyValue}>Copy value</button>
                </div>
              </div>
            {/if}
          {:else if diagnostic}
            <div class="empty"><p>Structure unavailable</p><button type="button" onclick={showDiagnostic}>Show diagnostic</button></div>
          {:else if ready && !hasDraftText}
            <div class="empty guide">
              <span class="empty-braces" aria-hidden="true">&#123; &#125;</span>
              <p>No JSON to inspect</p>
              <span>Paste JSON or open a file.</span>
              <button type="button" disabled={Boolean(canAddTab())} onclick={openExample}>Try an example</button>
            </div>
          {:else if ready}
            <div class="empty" role="status"><span class="busy">Reading JSON…</span></div>
          {/if}
        </section>
      {/if}
    </main>
    {/if}

    {#key active.id}
      <Records bind:this={records} id={active.id} privateTab={active.privateTab} source={active.large ? undefined : active.source} areaHeight={workbenchHeight}
        ready={ready && (!active.large || largeReady.has(active.id))} settings={diskOnly ? undefined : active.table}
        save={(state) => { active.table = state; changed(); }} reveal={revealRange} />
    {/key}
    </div>

    <footer class="status-bar">
      <span class="save-status" class:busy={!ready || opening || (!active.privateTab && status === 'Saving…')}
        class:failed={!active.privateTab && (recoveryError || status === 'Save failed')} role="status">{opening ? 'Opening JSON…' : active.privateTab ? 'Private · session only' : status}</span>
      <span class="document-status" class:failed={Boolean(diagnostic)}>
        {#if active.large}{(active.large.bytes / (1024 * 1024)).toFixed(1)} MiB · JSON
        {:else}{diagnostic ? 'Invalid or unsupported JSON' : nodes.length ? 'Valid JSON' : 'JSON'}{/if}
      </span>
    </footer>
  </div>
</div>
<Palette bind:this={palette} commands={paletteCommands} context={commandContext} privateContext={() => Boolean(active.privateTab)} />
{#if dragging}<div class="drop-zone" aria-hidden="true">Drop a JSON file</div>{/if}
