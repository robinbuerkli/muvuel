<script lang="ts">
  import { onMount, tick, untrack } from 'svelte';
  import { invoke } from '@tauri-apps/api/core';
  import { getCurrentWindow } from '@tauri-apps/api/window';
  import { SvelteMap, SvelteSet } from 'svelte/reactivity';
  import Source from './Source.svelte';
  import Tree from './Tree.svelte';
  import Large from './Large.svelte';
  import Workbench from './Workbench.svelte';
  import Breadcrumbs from './Breadcrumbs.svelte';
  import Palette from './Palette.svelte';
  import Find, { type FindOptions, type FindTarget } from './Find.svelte';
  import Records, { parseField, type TableState } from './Records.svelte';
  import type CoordinateMap from './CoordinateMap.svelte';
  import type { Availability, Mapping, MapSettings, Viewport } from './map/types';
  import type { Command } from './commands';
  import type { SourceFold } from './source-page';
  import { detectFormat, xmlPreview, type PayloadFormat } from './payload';
  import { draftBreadcrumbs, pointer, xmlPath, type Node } from './tree';

  type View = 'source' | 'split' | 'tree';
  type LargeFile = { bytes: number };
  type Tab = { id: number; title: string; source: string; format: PayloadFormat; formatExplicit?: boolean; privateTab?: boolean; view: View; expanded: number[]; selected: number | null; cursor: number; large?: LargeFile | null; scope?: number; page?: number; scrollRow?: number; scrollByte?: number; find?: FindOptions; table?: TableState; map?: MapSettings };
  type Workspace = { activeId: number; tabs: Tab[] };
  type Inspection = { nodes: Node[] } | { diagnostic: { message: string; offset: number } };
  type OpenedFile = { title: string; source: string; large: LargeFile | null; disk_only?: boolean; format?: PayloadFormat; records_scope?: number };

  const maxBytes = 1024 * 1024;
  const maxPasteBytes = 16 * maxBytes;
  const geoTypes = new Set(['Feature', 'FeatureCollection', 'Point', 'MultiPoint', 'LineString',
    'MultiLineString', 'Polygon', 'MultiPolygon', 'GeometryCollection']);
  const xFields = new Set(['lon', 'lng', 'long', 'longitude', 'x', 'e', 'east', 'easting', 'e_lv95']);
  const yFields = new Set(['lat', 'latitude', 'y', 'n', 'north', 'northing', 'n_lv95']);
  const unavailableMap: Availability = { geojson: false, array: false };
  const loadCoordinateMap = () => import('./CoordinateMap.svelte');
  const panes = [{ view: 'source', label: 'Source' }, { view: 'tree', label: 'Structure' }] as const;
  const appearances = ['system', 'light', 'dark'] as const;
  type Appearance = (typeof appearances)[number];
  const appearanceKey = 'muvuel.appearance';
  const layoutKey = 'muvuel.layout';
  const defaultShare = 0.56;
  const mac = /Mac/.test(navigator.platform);
  const mod = mac ? '⌘\u2009' : 'Ctrl+';
  const shiftMod = mac ? `${mod}⇧\u2009` : 'Ctrl+Shift+';
  const paletteShortcut = `${shiftMod}P`;
  const privateShortcut = `${shiftMod}T`;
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
    return { id: nextId++, title, source, format: detectFormat(title, source), view: 'split', expanded: [0], selected: null, cursor: 0 };
  }

  let tabs = $state<Tab[]>([draft()]);
  let appearance = $state(readAppearance());
  const savedLayout = readLayout();
  let sidebarCollapsed = $state(savedLayout.collapsed);
  let share = $state(savedLayout.share);
  let sidebar: HTMLElement;
  let sidebarToggle: HTMLButtonElement;
  let activeId = $state(1);
  let normalActiveId = 1;
  let normalLayout = savedLayout;
  const active = $derived(tabs.find((tab) => tab.id === activeId)!);
  const spreadsheetFormat = $derived(active.large && active.format === 'json'
    ? /\.(csv|xlsx)$/i.exec(active.title)?.[1].toUpperCase() : undefined);
  const harCapture = $derived(active.large && active.format === 'json' && /\.har$/i.test(active.title));
  let ready = $state(false);
  let recoveryError = $state(false);
  let status = $state('Restoring session…');
  let error = $state('');
  let editor = $state<Source>();
  let previewEditor = $state<Source>();
  let draftReveal = $state.raw<{ id: number; start: number; end: number }>();
  const draftPreviews = new SvelteMap<number, { original: string; view: ReturnType<typeof xmlPreview> }>();
  const draftPreview = $derived(draftPreviews.get(activeId)?.original === active.source ? draftPreviews.get(activeId)?.view : undefined);
  let tree = $state<Tree>();
  let largeView = $state<Large>();
  let find = $state<Find>();
  let records = $state<Records>();
  let mapPane = $state<CoordinateMap>();
  const streetBasemaps = new SvelteMap<number, File>();
  let mapToggle = $state<HTMLButtonElement>();
  const mapOpen = $derived(ready && active.format === 'json' && Boolean(active.map?.open));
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

  function readLayout() {
    try {
      const saved = JSON.parse(localStorage.getItem(layoutKey) ?? '{}');
      if (saved && typeof saved === 'object') return {
        collapsed: saved.collapsed === true,
        share: typeof saved.share === 'number' && saved.share > 0 && saved.share < 1 ? saved.share : defaultShare,
      };
    } catch { /* Unavailable or invalid preferences use the default layout. */ }
    return { collapsed: false, share: defaultShare };
  }

  function persistLayout() {
    if (active.privateTab) return;
    try { localStorage.setItem(layoutKey, JSON.stringify({ collapsed: sidebarCollapsed, share })); }
    catch { /* Layout still applies in this window. */ }
  }

  async function toggleSidebar() {
    const focusToggle = document.activeElement === sidebarToggle
      || (!sidebarCollapsed && sidebar?.contains(document.activeElement));
    sidebarCollapsed = !sidebarCollapsed;
    persistLayout();
    if (focusToggle) {
      await tick();
      sidebarToggle?.focus({ preventScroll: true });
    }
  }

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

  const inspections = new SvelteMap<number, { source: string; format: PayloadFormat; result: Inspection }>();
  const indexing = new SvelteSet<number>();
  const indexAttempts = new Set<number>();
  const diskStructures = new SvelteSet<number>();
  const diskIndexErrors = new SvelteMap<number, string>();
  const diskStructure = $derived(diskStructures.has(activeId));
  const largeLoads = new Map<number, Promise<void>>();
  const largeReady = new SvelteSet<number>();
  const textOnly = new SvelteSet<number>();
  const diskOnly = $derived(textOnly.has(activeId));
  const formattedPreviews = new SvelteSet<number>();
  const preparingPreviews = new SvelteSet<number>();
  const sourceFolds = new Map<number, { editor: { from: number; to: number }[]; raw: SourceFold[]; preview: SourceFold[] }>();
  function foldsFor(id: number) {
    let folds = sourceFolds.get(id);
    if (!folds) {
      folds = { editor: [], raw: [], preview: [] };
      sourceFolds.set(id, folds);
    }
    return folds;
  }
  const inspected = $derived(inspections.get(active.id));
  const result = $derived(inspected?.source === active.source && inspected.format === active.format ? inspected.result : undefined);
  const nodes = $derived(result && 'nodes' in result ? result.nodes : []);
  const diagnostic = $derived(result && 'diagnostic' in result ? result.diagnostic : undefined);
  const selected = $derived(nodes[active.selected ?? 0]);
  const path = $derived(selected ? (active.format === 'xml' ? xmlPath(nodes, active.selected ?? 0) : pointer(nodes, active.selected ?? 0)) : null);
  const breadcrumbs = $derived(selected ? draftBreadcrumbs(nodes, active.selected ?? 0, active.format) : []);
  const hasDraftText = $derived(!active.large && Boolean(active.source.trim()));

  const mapScope = $derived(active.selected ?? (active.large ? active.scope ?? 0 : 0));
  let mapMetadata = $state.raw<{ id: number; scope: number; current: Availability; root: Availability }>();
  const currentMap = $derived(active.format !== 'json' ? unavailableMap : !active.large
    ? draftMapAvailability(mapScope)
    : mapMetadata?.id === activeId && mapMetadata.scope === mapScope ? mapMetadata.current : unavailableMap);
  const rootMap = $derived(active.format !== 'json' ? unavailableMap : !active.large
    ? draftMapAvailability(0) : mapMetadata?.id === activeId ? mapMetadata.root : unavailableMap);

  function draftMapAvailability(scope: number): Availability {
    const node = nodes[scope];
    if (node?.kind === 'array') {
      for (let id = scope + 1, sampled = 0; id < node.next && sampled < 12; id = nodes[id].next, sampled++) {
        const row = nodes[id];
        if (row.kind === 'array' && row.children >= 2 && row.children <= 3) {
          let numbers = 0;
          for (let item = id + 1; item < row.next; item = nodes[item].next) {
            if (nodes[item].kind === 'number') numbers++;
          }
          if (numbers >= 2) return { array: true, geojson: false };
        } else if (row.kind === 'object') {
          let x = false;
          let y = false;
          for (let item = id + 1, scanned = 0; item < row.next && scanned < 256; item = nodes[item].next, scanned++) {
            const child = nodes[item];
            if (child.kind !== 'number' && child.kind !== 'string' && child.kind !== 'null') continue;
            const key = child.label.toLowerCase();
            x ||= xFields.has(key);
            y ||= yFields.has(key);
            if (x && y) return { array: true, geojson: false };
          }
        }
      }
      return unavailableMap;
    }
    if (node?.kind !== 'object') return unavailableMap;
    for (let id = scope + 1, scanned = 0; id < node.next && scanned < 256; id = nodes[id].next, scanned++) {
      const child = nodes[id];
      if (child.label !== 'type' || child.kind !== 'string') continue;
      try {
        if (geoTypes.has(JSON.parse(child.preview))) return { array: false, geojson: true };
      } catch { /* A truncated preview cannot be a supported type. */ }
    }
    return unavailableMap;
  }

  $effect(() => {
    const id = activeId;
    const scope = mapScope;
    if (!active.large || active.format !== 'json' || !largeReady.has(id) || diskOnly) return;
    let current = true;
    const root = invoke<Availability>('coordinate_map_availability', { id, scope: 0 });
    void Promise.all([root, scope === 0 ? root : invoke<Availability>('coordinate_map_availability', { id, scope })])
      .then(([root, selected]) => { if (current) mapMetadata = { id, scope, root, current: selected }; })
      .catch(() => {});
    return () => { current = false; };
  });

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
  let queued: { id: number; source: string; format: PayloadFormat } | undefined;
  async function parseLatest() {
    if (parsing) return;
    parsing = true;
    try {
      while (queued) {
        const job = queued;
        queued = undefined;
        try {
          const result = await invoke<Inspection>('inspect', { source: job.source, format: job.format });
          if (tabs.some((tab) => tab.id === job.id && tab.source === job.source && tab.format === job.format)) {
            inspections.set(job.id, { source: job.source, format: job.format, result });
          }
        } catch {
          if (tabs.some((tab) => tab.id === job.id && tab.source === job.source && tab.format === job.format)) {
            inspections.set(job.id, { source: job.source, format: job.format, result: { diagnostic: { message: 'Inspection could not finish.', offset: 0 } } });
          }
        }
      }
    } finally {
      parsing = false;
    }
  }

  $effect(() => {
    const { id, source, format } = active;
    if (!ready || !source.trim() || result) return;
    const timer = setTimeout(() => {
      queued = { id, source, format };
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
        tabs = workspace.tabs.map(tab => ({ ...tab, format: tab.format ?? 'json' }));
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
    if (activate) activateTab(tab, Boolean(active.privateTab));
    changed(!tab.privateTab);
  }

  async function indexLarge(id: number, format: PayloadFormat) {
    if (indexAttempts.has(id)) return;
    indexAttempts.add(id);
    indexing.add(id);
    try {
      let disk = false;
      if (format === 'xml') disk = await invoke<boolean>('index_xml', { id });
      else await invoke('index_json', { id });
      if (!disk && tabs.some(tab => tab.id === id && tab.format === format)) {
        if (format === 'json') diskStructures.add(id);
        textOnly.delete(id);
      }
    } catch (reason) {
      if (tabs.some(tab => tab.id === id)) diskIndexErrors.set(id, String(reason));
    } finally {
      indexing.delete(id);
    }
  }

  function loadLarge(id: number, replace = false) {
    const existing = largeLoads.get(id);
    if (existing) return existing;
    const format = tabs.find(tab => tab.id === id)?.format ?? 'json';
    const load = invoke<'indexed' | 'text' | 'diskStructure'>('restore_large', { id, format, replace }).then((mode) => {
      if (tabs.some((tab) => tab.id === id)) {
        if (mode === 'text') textOnly.add(id);
        else textOnly.delete(id);
        if (mode === 'diskStructure') diskStructures.add(id);
        else diskStructures.delete(id);
        largeReady.add(id);
        if (mode === 'text') void indexLarge(id, format);
      }
    }).catch((reason: unknown) => {
      if (tabs.find(tab => tab.id === id)?.map?.open) diskIndexErrors.set(id, String(reason));
      throw reason;
    }).finally(() => {
      largeLoads.delete(id);
      if (!tabs.some((tab) => tab.id === id)) void invoke('close_large', { id }).catch(() => {});
    });
    largeLoads.set(id, load);
    return load;
  }

  function activateTab(tab: Tab, wasPrivate: boolean) {
    if (tab.privateTab && !wasPrivate) {
      normalLayout = { collapsed: sidebarCollapsed, share };
    } else if (!tab.privateTab && wasPrivate) {
      sidebarCollapsed = normalLayout.collapsed;
      share = normalLayout.share;
    }
    activeId = tab.id;
    if (!tab.privateTab) normalActiveId = tab.id;
  }

  function switchTab(id: number) {
    const tab = tabs.find(item => item.id === id);
    if (!tab || id === activeId) return;
    activateTab(tab, Boolean(active.privateTab));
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
      indexAttempts.delete(id);
      textOnly.delete(id);
      diskStructures.delete(id);
      diskIndexErrors.delete(id);
      formattedPreviews.delete(id);
      preparingPreviews.delete(id);
      void invoke('close_large', { id }).catch(() => {});
    }
    inspections.delete(id);
    draftPreviews.delete(id);
    streetBasemaps.delete(id);
    sourceFolds.delete(id);
    const previousNormal = normalActiveId;
    if (tabs.length === 0) tabs.push(draft());
    if (id === activeId) activateTab(tabs[Math.min(index, tabs.length - 1)], Boolean(tab.privateTab));
    changed(!tab.privateTab || normalActiveId !== previousNormal);
  }

  function edit(source: string) {
    if (active.source === source) return;
    if (selectedMatch) foundNode = undefined;
    if (!active.source.trim() && !active.formatExplicit && detectFormat(active.title, source) === 'xml') active.format = 'xml';
    active.source = source;
    if (active.map?.scope && active.map.path == null) active.map = undefined;
    else if (active.map?.open) active.map.open = false;
    draftReveal = undefined;
    draftPreviews.delete(activeId);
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
      const { title, source, large, disk_only, records_scope: scope, format = detectFormat(file.title, file.source) } = file;
      if (disk_only) textOnly.add(id);
      const columns = /\.har$/i.test(title)
        ? [['request', 'method'], ['request', 'url'], ['response', 'status'], ['time'], ['startedDateTime']]
        : [];
      const table = scope === undefined ? undefined : { open: true, query: { scope, filters: [], any: false, columns }, named: [] };
      const structureScope = /\.xlsx$/i.test(title) ? undefined : scope;
      insertTab({ title, source, large, format, id, privateTab: privateTab || undefined, view: large && format === 'json' && !disk_only ? 'tree' : 'split', expanded: [0], selected: null, cursor: 0, scope: structureScope, table },
        activeId === requestedFrom);
    } catch (reason) {
      error = String(reason);
    } finally {
      opening = false;
    }
  }

  function openFile(path?: string) {
    return openDocument((id, privateTab) => invoke('open_file', { id, path, privateTab }));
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
      error = 'Use Open file for documents larger than 16 MiB.';
    } else {
      void openDocument((id, privateTab) => invoke('paste_large', { id, title: detectFormat('', source) === 'xml' ? 'Pasted XML' : 'Pasted JSON', source, privateTab }));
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
      error = 'Use Open file for documents larger than 16 MiB.';
      return;
    }
    await openDocument(async (id, privateTab) => {
      const bytes = await file.arrayBuffer();
      if (/\.xlsx$/i.test(file.name)) {
        const metadata = new TextEncoder().encode(JSON.stringify([id, file.name, privateTab]) + '\n');
        const payload = new Uint8Array(metadata.length + bytes.byteLength);
        payload.set(metadata);
        payload.set(new Uint8Array(bytes), metadata.length);
        return invoke('import_xlsx', payload);
      }
      let source: string;
      try {
        source = new TextDecoder('utf-8', { fatal: true, ignoreBOM: true }).decode(bytes);
      } catch {
        throw new Error('Could not read the file as UTF-8.');
      }
      if (file.size > maxBytes || /\.(csv|har)$/i.test(file.name)) {
        return invoke('paste_large', { id, title: file.name, source, privateTab });
      }
      return { title: file.name, source, large: null };
    });
  }

  function changeView(view: View) {
    hideMap();
    if (active.view === view || (diskOnly && view !== 'source')) return;
    active.view = view;
    changed();
  }

  function togglePane(pane: 'source' | 'tree') {
    if (mapOpen) { changeView(pane); return; }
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
    hideMap();
    if (active.view === 'tree') changeView('split');
    await tick();
    if (activeId === id && !palette.isOpen()) {
      draftReveal = { id, start, end };
      if (draftPreview) previewEditor?.jump(draftPreview.displayAt(start), draftPreview.displayAt(end, start === end ? 'start' : 'end'), focus);
      else editor?.jump(start, end, focus);
    }
  }

  function revealRange(start: number, end: number, focus = true) {
    if (!active.large) return jump(start, end, focus);
    hideMap();
    highlight = { id: activeId, start, end };
    sourceJump++;
    active.cursor = start;
    active.scrollByte = undefined;
    if (active.view === 'tree') changeView('split');
    else changed();
  }

  function revealFind([start, end]: [number, number], target?: FindTarget | null) {
    foundNode = target ? { id: activeId, target } : undefined;
    if (active.large) active.selected = target?.node ?? null;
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

  function hideMap() {
    if (active.map?.open) {
      active.map.open = false;
      changed();
    }
  }

  const geoScope = $derived(currentMap.geojson ? mapScope : rootMap.geojson ? 0 : undefined);
  const mapAvailable = $derived(currentMap.array || geoScope !== undefined);
  function openMap(scope = geoScope ?? active.map?.scope) {
    if (scope === undefined || active.format !== 'json') return;
    const scopePath = !active.large && nodes[scope] ? pointer(nodes, scope) : undefined;
    const previous = active.map;
    const same = previous && (previous.path != null
      ? scopePath === previous.path : scope === previous.scope);
    active.map = { ...(same ? previous : undefined), open: true, scope, path: scopePath };
    changed();
  }

  function mapCoordinates() {
    if (mapOpen && active.map?.scope === mapScope && mapPane) {
      void mapPane.editMapping();
    } else openMap(mapScope);
  }

  function saveMapMapping(mapping: Mapping) {
    if (!active.map) return;
    active.map.viewport = undefined;
    active.map.mapping = mapping;
    changed();
  }

  function saveMapViewport(viewport: Viewport) {
    if (!active.map?.open || active.map.viewport?.every((value, index) => value === viewport[index])) return;
    active.map.viewport = viewport;
    changed();
  }

  async function closeMap() {
    hideMap();
    await tick();
    mapToggle?.focus({ preventScroll: true });
  }

  async function revealMapSource(start: number, end: number) {
    const id = activeId;
    await revealRange(start, end);
    if (activeId === id && active.large) await focusPane('source');
  }

  function recordScope() {
    return active.large ? largeView?.recordScope() : selectedMatch?.records ?? selected?.records ?? (selected?.kind === 'array' ? active.selected ?? 0 : undefined);
  }

  function openRecords(scope = recordScope()) {
    if (scope === undefined) return;
    hideMap();
    const targetPath = active.format === 'json' && !active.large && nodes[scope] ? pointer(nodes, scope) : null;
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
    const suffix = '.' + active.format;
    const title = active.title.toLowerCase().endsWith(suffix) ? active.title : active.title + suffix;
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
    if (draftPreviews.delete(id)) {
      await tick();
      if (activeId === id && draftReveal?.id === id) void jump(draftReveal.start, draftReveal.end, false);
      return;
    }
    if (formattedPreviews.delete(id)) return;
    preparingPreviews.add(id);
    error = '';
    try {
      if (active.large) {
        await invoke('prepare_format', { id });
        if (!tabs.some((tab) => tab.id === id)) return;
        formattedPreviews.add(id);
      } else {
        const { source } = active;
        const layout = await invoke<[number, number][]>('xml_preview', { source });
        if (!tabs.some(tab => tab.id === id && tab.source === source && tab.format === 'xml')) return;
        draftPreviews.set(id, { original: source, view: xmlPreview(source, layout) });
        await tick();
        if (activeId === id) {
          const selection = draftReveal?.id === id ? draftReveal : { start: active.cursor, end: active.cursor };
          void jump(selection.start, selection.end, false);
        }
      }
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
  async function goToAncestor(index: number) {
    const id = activeId;
    await showNode(index);
    if (activeId !== id) return;
    tree?.reveal(index);
    await focusPane('tree');
  }
  function showDiagnostic() { if (diagnostic) return jump(diagnostic.offset); }
  function copyValue() { if (selected) return copy(active.source.slice(selected.start, selected.end)); }
  function copyPointer() { if (path !== null) return copy(path); }
  function retrySave() { return save().catch(() => {}); }

  async function focusPane(pane: 'source' | 'tree') {
    const id = activeId;
    if (diskOnly && pane === 'tree') return;
    hideMap();
    if (active.view !== 'split' && active.view !== pane) changeView('split');
    await tick();
    if (id !== activeId || palette.isOpen()) return;
    if (pane === 'source' && (previewEditor || editor)) (previewEditor ?? editor)?.focus();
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
    active.format === 'xml' ? 'XML supports a display-only preview.' : Boolean(active.large) !== large ? (large ? 'Choose a read-only file.' : 'An editable draft is required.')
    : exporting || formatting !== null ? 'Another export or format is running.'
    : diskOnly || diskStructure ? 'Formatted copies require an in-memory index.'
    : large ? (largeReady.has(active.id) ? undefined : 'Wait for the file to open.')
    : hasDraftText ? undefined : 'Enter a JSON value first.');
  const exportDisabled = () => whenReady() ?? (exporting || formatting !== null ? 'Another export or format is running.'
    : active.large || !active.source ? 'An editable draft with content is required.' : undefined);
  const previewDisabled = () => whenReady() ?? (preparingPreviews.has(activeId) ? 'Preparing the formatted preview.' : !active.large ? (active.format !== 'xml' || !nodes.length ? 'Open a valid XML draft or a read-only document.' : undefined)
    : diskOnly || diskStructure ? 'Formatted preview requires an in-memory index.'
    : !largeReady.has(activeId) ? 'Wait for the file to open.'
    : undefined);
  const openExample = () => addTab('Example.json', example, active.privateTab);

  async function setFormat(format: PayloadFormat) {
    const tab = active;
    tab.formatExplicit = true;
    if (format === tab.format) { changed(); return; }
    tab.format = format;
    tab.expanded = [0];
    tab.selected = null;
    tab.scope = 0;
    tab.page = 0;
    tab.scrollRow = undefined;
    tab.table = undefined;
    tab.map = undefined;
    tab.view = 'split';
    foundNode = undefined;
    highlight = undefined;
    formattedPreviews.delete(tab.id);
    draftPreviews.delete(tab.id);
    sourceFolds.delete(tab.id);
    if (tab.large) {
      largeReady.delete(tab.id);
      indexAttempts.delete(tab.id);
      diskIndexErrors.delete(tab.id);
      try { await loadLarge(tab.id, true); } catch (reason) { if (activeId === tab.id) error = String(reason); }
    }
    changed(!tab.privateTab);
  }

  const formatSelectionDisabled = () => whenReady() ?? (spreadsheetFormat || harCapture
    ? 'This file format is set by its extension.'
    : active.privateTab && active.large ? 'The format is fixed for a read-only private tab.'
    : indexing.has(activeId) || largeLoads.has(activeId) ? 'Wait for the document to finish opening.' : undefined);

  const setFormatCommand: Command = {
    id: 'set-format', label: 'Set Format…', disabled: formatSelectionDisabled,
    pick: () => (['json', 'xml'] as const).map(format => ({ id: 'format-' + format, label: format.toUpperCase(),
      run: () => setFormat(format) })),
  };

  const commands: Command[] = [
    setFormatCommand,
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
    { id: 'find-results', label: 'Toggle Find Results', aliases: ['search matches'], disabled: whenReady, run: () => find?.toggleResults() },
    { id: 'find-next', label: 'Next Match', disabled: () => find?.matchUnavailable() ?? (find ? undefined : 'Open Find.'), run: () => find?.move(1) },
    { id: 'find-previous', label: 'Previous Match', disabled: () => find?.matchUnavailable() ?? (find ? undefined : 'Open Find.'), run: () => find?.move(-1) },
    { id: 'find-cancel', label: 'Cancel Search', disabled: () => find?.cancelUnavailable() ?? (find ? undefined : 'Open Find.'), run: () => find?.cancel() },
    { id: 'open-map', label: 'Open Map', aliases: ['geojson', 'coordinate map'],
      disabled: () => whenReady() ?? (!mapAvailable ? 'Select a GeoJSON value or a coordinate array.' : undefined),
      run: () => openMap(currentMap.array ? mapScope : undefined) },
    { id: 'map-coordinates', label: 'Map Coordinates', aliases: ['axes', 'coordinate system', 'CRS'],
      disabled: () => whenReady() ?? (!currentMap.array ? 'Select a JSON array.' : undefined), run: mapCoordinates },
    { id: 'fit-map', label: 'Fit Map to Features',
      disabled: () => mapPane ? mapPane.fitUnavailable() : 'Open the Map view first.', run: () => mapPane?.fit() },
    { id: 'map-feature-source', label: 'Show Selected Feature in Source',
      disabled: () => mapPane ? mapPane.sourceUnavailable() : 'Open the Map view first.', run: () => mapPane?.showSource() },
    { id: 'open-records', label: 'Open Records Table', aliases: ['array table', 'rows'], disabled: () => whenReady() ??
      (recordScope() === undefined ? 'Select an array of objects in Structure.' : undefined), run: () => openRecords() },
    { id: 'add-filter', label: 'Add Filter', disabled: () => records?.unavailable(), run: () => records?.focusFilter() },
    { id: 'sort-by', label: 'Sort By', disabled: () => records?.unavailable(), run: () => records?.focusSort() },
    { id: 'apply-records-view', label: 'Apply Records View…', aliases: ['saved filters', 'saved view'],
      disabled: () => records?.unavailable() ?? (!active.table?.named.length ? 'Save a Records view first.' : undefined),
      pick: () => records?.viewCommands() ?? [] },
    { id: 'reset-filters', label: 'Reset Filters', disabled: () => records?.unavailable() ??
      (!active.table?.query.filters.length ? 'There are no active filters.' : undefined), run: () => records?.resetFilters() },
    { id: 'copy-rows', label: 'Copy Matching Rows', disabled: () => records?.exportUnavailable(), run: () => records?.send('copy') },
    { id: 'export-rows', label: 'Export Matching Rows', disabled: () => records?.exportUnavailable(), run: () => records?.send('export') },
    { id: 'export-rows-csv', label: 'Export Matching Rows as CSV', disabled: () => records?.exportUnavailable(), run: () => records?.send('export', 'csv') },
    { id: 'export-rows-xlsx', label: 'Export Matching Rows as XLSX', disabled: () => records?.exportUnavailable(), run: () => records?.send('export', 'xlsx') },
    { id: 'format', label: 'Format JSON', aliases: ['pretty print', 'pretty', 'indent'], disabled: () => formatDisabled(false), run: formatDocument },
    { id: 'formatted-preview', label: 'Toggle Formatted Preview', aliases: ['format read-only', 'preview formatted', 'show original'], disabled: previewDisabled, run: toggleFormattedPreview },
    { id: 'formatted-copy', label: 'Save Formatted Copy…', disabled: () => formatDisabled(true), run: formatDocument },
    { id: 'export', label: 'Export JSON…', aliases: ['save as'], shortcut: `${mod}S`, disabled: exportDisabled, run: exportDraft },
    { id: 'paste', label: 'Paste Payload', shortcut: `${mod}V`, disabled: () => whenReady() ?? (!editor || active.large || !navigator.clipboard?.readText
      ? 'Use your system paste shortcut in an editable draft.' : undefined), run: pasteDraft },
    ...(['undo', 'redo'] as const).map((direction) => ({ id: direction, label: direction === 'undo' ? 'Undo Edit' : 'Redo Edit',
      shortcut: direction === 'undo' ? `${mod}Z` : mac ? `${shiftMod}Z` : 'Ctrl+Y', disabled: () => editor?.hasHistory(direction) ? undefined : `No edits to ${direction}.`,
      run: () => { editor?.applyHistory(direction); void focusPane('source'); } })),
    ...panes.flatMap(({ view, label }) => [
      { id: `focus-${view}`, label: `Focus ${label}`, aliases: view === 'tree' ? ['focus tree'] : ['focus editor', 'focus JSON'], disabled: () => whenReady() ?? (diskOnly && view === 'tree' ? 'Only the Source pane is available.' : undefined), run: () => focusPane(view) },
      { id: `toggle-${view}`, label: `Toggle ${label} Pane`, aliases: [`show ${label}`, `hide ${label}`,
        ...(view === 'source' ? ['toggle JSON pane', 'show JSON', 'hide JSON'] : [])],
        disabled: () => whenReady() ?? (diskOnly ? 'Only the Source pane is available.' : !mapOpen && active.view === view ? `${label} is the only visible pane.` : undefined), run: () => togglePane(view) }
    ]),
    { id: 'both-panes', label: 'Show Both Panes', aliases: ['split'], disabled: () => whenReady() ?? (diskOnly ? 'Only the Source pane is available.' : !mapOpen && active.view === 'split' ? 'Both panes are already visible.' : undefined), run: () => changeView('split') },
    { id: 'toggle-sidebar', label: 'Toggle Document Sidebar', aliases: ['collapse sidebar', 'show documents'], run: toggleSidebar },
    { id: 'focus-divider', label: 'Focus Pane Divider', aliases: ['resize split'],
      disabled: () => document.querySelector('.pane-divider') ? undefined : 'Show both panes to resize them.',
      run: async () => { await tick(); document.querySelector<HTMLElement>('.pane-divider')?.focus(); } },
    { id: 'reset-split', label: 'Reset Pane Sizes', disabled: () => share === defaultShare ? 'The split already uses its default size.' : undefined,
      run: () => { share = defaultShare; persistLayout(); } },
    ...appearances.map((mode) => ({ id: `appearance-${mode}`, label: `${mode[0].toUpperCase()}${mode.slice(1)} Appearance`,
      aliases: [`${mode} theme`], disabled: () => appearance === mode ? 'Already selected.' : undefined, run: () => { appearance = mode; } })),
    { id: 'show-source', label: 'Show Selected Value in Source', aliases: ['jump to source', 'show selected value in JSON'], disabled: selectedRequired, run: showSelected },
    { id: 'diagnostic', label: 'Show Diagnostic', aliases: ['parse error'], disabled: () => diagnostic ? undefined : 'No draft diagnostic.', run: showDiagnostic },
    { id: 'copy-value', label: 'Copy JSON Value', aliases: ['copy value'], disabled: selectedRequired, run: copyValue },
    { id: 'copy-pointer', get label() { return active.format === 'xml' ? 'Copy XML Path' : 'Copy JSON Pointer'; }, aliases: ['copy path'], disabled: () => selectedRequired() ?? (path === null ? 'Duplicate keys make this pointer ambiguous.' : undefined), run: copyPointer },
    ...([true, false]).map((expand) => ({ id: expand ? 'expand' : 'collapse', label: expand ? 'Expand Selected Branch' : 'Collapse Selected Branch',
      disabled: () => !selected?.children ? 'Select a branch in Structure.' : active.expanded.includes(active.selected ?? 0) === expand ? 'The branch is already in that state.' : undefined,
      run: () => { toggleNode(active.selected ?? 0); return focusPane('tree'); } })),
    { id: 'tree-parent', label: 'Go to Parent Value', disabled: () => selected?.parent == null ? 'Select a value with a parent.' : undefined,
      run: async () => { const parent = selected?.parent; const id = activeId; await focusPane('tree'); if (id === activeId && parent != null) tree?.reveal(parent); } },
    { id: 'retry-save', label: 'Retry Session Save', disabled: () => status === 'Save failed' ? undefined : 'There is no failed save to retry.', run: retrySave },
  ];
  const paletteCommands = $derived([
    ...commands.filter(command => {
      if (command.id === 'open-map') return mapAvailable;
      if (command.id === 'map-coordinates') return currentMap.array;
      if (command.id === 'fit-map' || command.id === 'map-feature-source') return mapOpen;
      return true;
    }),
    ...(largeView?.getCommands() ?? []),
  ]);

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

{#snippet sidebarControl()}
  <button type="button" class="icon-button sidebar-toggle" bind:this={sidebarToggle}
    aria-label={sidebarCollapsed ? 'Expand sidebar' : 'Collapse sidebar'}
    aria-expanded={!sidebarCollapsed} aria-controls="document-sidebar"
    title={sidebarCollapsed ? 'Expand sidebar' : 'Collapse sidebar'} onclick={toggleSidebar}>
    <span class="pane-icon sidebar-icon" aria-hidden="true"></span>
  </button>
{/snippet}

<div class="app-shell" class:sidebar-collapsed={sidebarCollapsed}>
  <aside class="sidebar" id="document-sidebar" aria-label="Workspace" bind:this={sidebar} hidden={sidebarCollapsed}>
    {#if !sidebarCollapsed}
    <div class="brand"><span class="mark" aria-hidden="true">&#123;&#125;</span><strong>Muvuel</strong>{@render sidebarControl()}</div>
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
              onclick={() => switchTab(tab.id)} oncontextmenu={(event) => { event.preventDefault(); switchTab(tab.id); if (!setFormatCommand.disabled?.()) palette.open(setFormatCommand); }} disabled={!ready}><span class="file-symbol" aria-hidden="true">&#123;&#125;</span><span class="tab-name">{tab.title}</span>{#if tab.privateTab}<span class="private-mark">Private</span>{/if}</button>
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
    {/if}
  </aside>

  <div class="workspace">
    <header class="document-bar">
      <div class="document-title">
        {#if sidebarCollapsed}{@render sidebarControl()}{/if}
        <span class="file-symbol" aria-hidden="true">&#123;&#125;</span><h1 title={active.title}>{active.title}</h1>
        {#if active.privateTab}<span class="private-mark">Private</span>{/if}
        <button type="button" aria-label="Set format" title={formatSelectionDisabled() ?? 'Set document format'} disabled={Boolean(setFormatCommand.disabled?.())}
          onclick={() => palette.open(setFormatCommand)}>{spreadsheetFormat ?? (harCapture ? 'HAR' : active.format.toUpperCase())}</button>
        {#if active.large}<span class="read-only">{spreadsheetFormat ? 'Imported as JSON' : indexing.has(activeId) ? `Indexing ${active.format.toUpperCase()}…` : diskOnly ? 'Text only' : diskStructure ? 'Disk-backed Structure' : 'Read-only'}</span>{/if}
      </div>
      <div class="document-tools">
        {#if sidebarCollapsed}
          <button type="button" class="icon-button" aria-label="Open file" disabled={Boolean(openDisabled())}
            title={openDisabled() ?? `Open file (${mod}O)`} onclick={() => openFile()}>
            <span class={opening ? 'busy' : 'folder-icon'} aria-hidden="true"></span>
          </button>
          <button type="button" class="icon-button" aria-label="Command Palette" title={`Command Palette (${paletteShortcut})`} onclick={() => palette.open()}>
            <span class="search-icon" aria-hidden="true"></span>
          </button>
        {/if}
        <button type="button" class="icon-button" aria-label="Find in document" title={'Find in document (' + mod + 'F)'} disabled={!ready}
          onclick={() => find?.open()}><span class="search-icon" aria-hidden="true"></span></button>
        {#if (active.large && !diskOnly && !diskStructure) || (!active.large && active.format === 'xml')}
          <button type="button" aria-label="Formatted preview" aria-pressed={formattedPreviews.has(activeId) || Boolean(draftPreview)}
            title={formattedPreviews.has(activeId) || draftPreview ? 'Show original source' : 'Preview formatted source'}
            disabled={Boolean(previewDisabled())} onclick={toggleFormattedPreview}>
            <span class:busy={preparingPreviews.has(activeId)}>{preparingPreviews.has(activeId) ? 'Preparing…' : formattedPreviews.has(activeId) || draftPreview ? 'Show original' : 'Preview formatted'}</span>
          </button>
          {#if active.format === 'json'}<button type="button" disabled={Boolean(formatDisabled(true))} onclick={formatDocument}>
            <span class:busy={formatting === active.id}>{formatting === active.id ? 'Saving formatted copy…' : 'Save formatted copy'}</span>
          </button>{/if}
        {:else if !active.large}
          <button type="button" disabled={Boolean(formatDisabled(false))} onclick={formatDocument}>
            <span class:busy={formatting === active.id}>{formatting === active.id ? 'Formatting…' : 'Format JSON'}</span>
          </button>
        {/if}
        {#if !active.large}<button type="button" disabled={Boolean(exportDisabled())} onclick={exportDraft}>Export {active.format.toUpperCase()}</button>{/if}
        {#if ready && active.format === 'json' && (mapAvailable || mapOpen)}
          <button type="button" bind:this={mapToggle} aria-pressed={mapOpen}
            onclick={() => mapOpen ? closeMap() : openMap(currentMap.array ? mapScope : undefined)}>Map</button>
        {/if}
        {#if !diskOnly}<div class="pane-toggles" role="group" aria-label="Visible panes">
          {#each panes as pane}
            {@const onlyPane = !mapOpen && active.view === pane.view}
            <button class="icon-button" type="button" aria-label={`${pane.label} pane`} aria-pressed={!mapOpen && (onlyPane || active.view === 'split')}
              aria-disabled={onlyPane} disabled={!ready}
              title={onlyPane ? `${pane.label} is the only visible pane` : `${active.view === 'split' ? 'Hide' : 'Show'} ${pane.label}`}
              onclick={() => togglePane(pane.view)}>
              <span class={`pane-icon ${pane.view}-icon`} aria-hidden="true"></span>
            </button>
          {/each}
        </div>{/if}
      </div>
    </header>

    {#if error || diskIndexErrors.has(activeId)}
      <div class="notice" role="alert"><span>{error || diskIndexErrors.get(activeId)}</span>
        {#if status === 'Save failed'}<button type="button" onclick={retrySave}>Retry save</button>{/if}
        {#if closeFailed}
          <button type="button" onclick={() => getCurrentWindow().destroy()}>Quit without saving</button>
        {/if}
        <button type="button" aria-label="Dismiss message" onclick={() => { if (!error) diskIndexErrors.delete(activeId); error = ''; closeFailed = false; }}>×</button>
      </div>
    {/if}

    {#key active.id + active.format}
      <Find bind:this={find} id={active.id} format={active.format} source={active.large ? undefined : active.source} saved={active.find} diskOnly={diskOnly || diskStructure} {nodes}
        ready={ready && (!active.large || largeReady.has(active.id))}
        save={(options) => { active.find = options; changed(); }} reveal={revealFind}
        dismiss={() => { if (mapOpen) mapToggle?.focus(); else void focusPane(!diskOnly && active.view === 'tree' ? 'tree' : 'source'); }} />
    {/key}

    {#if mapOpen && active.map}
      {#key active.id + ':' + active.map.scope}
        {#await loadCoordinateMap()}
          <div class="map-loading" role="status">Loading coordinate map…</div>
        {:then { default: MapPane }}
          <MapPane bind:this={mapPane} id={active.id} source={active.large ? undefined : active.source} settings={active.map}
            privateTab={Boolean(active.privateTab)}
            ready={ready && (!active.large || (largeReady.has(active.id) && !diskOnly))}
            loadError={active.large ? diskIndexErrors.get(active.id) : undefined}
            basemap={streetBasemaps.get(active.id)} setBasemap={(file) => {
              if (file) streetBasemaps.set(active.id, file);
              else streetBasemaps.delete(active.id);
            }}
            arrayHint={active.map.scope === mapScope ? currentMap.array : Boolean(active.map.mapping)}
            close={closeMap} confirm={saveMapMapping} moved={saveMapViewport} reveal={revealMapSource} />
        {:catch reason}
          <div class="notice" role="alert"><span>{String(reason)}</span><button type="button" onclick={closeMap}>Close map</button></div>
        {/await}
      {/key}
    {/if}

    <div class="workbench-area" class:map-hidden={mapOpen} bind:clientHeight={workbenchHeight}>
    {#if active.large}
      {#key active.id + active.format}
        <Large bind:this={largeView} bind:share commit={persistLayout} id={active.id} bytes={active.large.bytes} format={active.format} view={diskOnly ? 'source' : active.view} {diskOnly} {diskStructure} scope={active.scope ?? 0} offset={active.page ?? 0} selectedNode={active.selected}
          position={active.cursor} end={highlight?.id === active.id && highlight.start === active.cursor ? highlight.end : undefined} ready={loadLarge}
          match={selectedMatch} formatted={formattedPreviews.has(activeId)} {sourceJump} storedFolds={foldsFor(active.id)}
          browse={(scope, offset) => { foundNode = undefined; active.selected = null; active.scope = scope; active.page = offset; active.scrollRow = undefined; changed(); }}
          resume={() => ({ row: active.scrollRow, byte: active.scrollByte })}
          remember={(field, position) => { if (active[field] !== position) { active[field] = position; changed(); } }}
          jump={(start, end, node) => { if (selectedMatch?.node !== node) foundNode = undefined; active.selected = node ?? null; revealRange(start, end); }}
          records={openRecords} />
      {/key}
    {:else}
    <Workbench split={active.view === 'split'} bind:share commit={persistLayout}>
    {#snippet children(divider)}
      <section id="workbench-source" class="pane source-pane" class:hidden={active.view === 'tree'} aria-label="Source" tabindex="-1">
        <div class="pane-head"><h2>Source</h2><span>UTF-8</span></div>
        {#if ready}
          {#key active.id + active.format}
            {#if draftPreview}
              <Source bind:this={previewEditor} source={draftPreview.text} format={active.format} cursor={0} {maxBytes}
                readOnly copyText={(start, end) => active.source.slice(draftPreview?.originalAt(start), draftPreview?.originalAt(end))}
                onEdit={() => {}} canEdit={() => false} onMove={() => {}} folds={[]} onFolds={() => {}} />
            {/if}
            <Source bind:this={editor} hidden={Boolean(draftPreview)} format={active.format} source={active.source} cursor={active.cursor} onEdit={edit} canEdit={bytesFit} {maxBytes}
              folds={foldsFor(active.id).editor} onFolds={(folds) => { foldsFor(active.id).editor = folds; }}
              onMove={(cursor) => { if (cursor !== active.cursor) { active.cursor = cursor; changed(); } }} />
          {/key}
        {/if}
        {#if diagnostic}<button type="button" class="diagnostic" onclick={showDiagnostic}>{diagnostic.message}</button>{/if}
      </section>

      {@render divider()}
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
                <Breadcrumbs items={breadcrumbs} format={active.format} navigate={(item) => goToAncestor(item.id)} />
                <div class="inspector-actions">
                  {#if recordScope() !== undefined}
                    {@const label = recordScope() === (active.selected ?? 0) ? 'Open records table' : 'Open containing records table'}
                    <button type="button" class="icon-button" aria-label={label} title={label} onclick={() => openRecords()}>
                      <span class="table-icon" aria-hidden="true"></span>
                    </button>
                  {/if}
                  <button type="button" disabled={path === null} onclick={copyPointer}>{active.format === 'xml' ? 'Copy path' : 'Copy pointer'}</button>
                  <button type="button" onclick={copyValue}>Copy value</button>
                </div>
              </div>
            {/if}
          {:else if diagnostic}
            <div class="empty"><p>Structure unavailable</p><button type="button" onclick={showDiagnostic}>Show diagnostic</button></div>
          {:else if ready && !hasDraftText}
            <div class="empty guide">
              <span class="empty-braces" aria-hidden="true">&#123; &#125;</span>
              <p>No document to inspect</p>
              <span>Paste a payload or open a file.</span>
              <button type="button" disabled={Boolean(canAddTab())} onclick={openExample}>Try an example</button>
            </div>
          {:else if ready}
            <div class="empty" role="status"><span class="busy">Reading document…</span></div>
          {/if}
        </section>
      {/if}
    {/snippet}
    </Workbench>
    {/if}

    {#key active.id + active.format}
      <Records bind:this={records} id={active.id} format={active.format} privateTab={active.privateTab} source={active.large ? undefined : active.source} areaHeight={workbenchHeight} structure={nodes}
        ready={ready && (!active.large || largeReady.has(active.id))} settings={diskOnly || diskStructure ? undefined : active.table}
        save={(state) => { active.table = state; changed(); }} reveal={revealRange} />
    {/key}
    </div>

    <footer class="status-bar">
      <span class="save-status" class:busy={!ready || opening || (!active.privateTab && status === 'Saving…')}
        class:failed={!active.privateTab && (recoveryError || status === 'Save failed')} role="status">{opening ? 'Opening document…' : active.privateTab ? 'Private · session only' : status}</span>
      <span class="document-status" class:failed={Boolean(diagnostic)}>
        {#if active.large}{(active.large.bytes / (1024 * 1024)).toFixed(1)} MiB · {active.format.toUpperCase()}
        {:else}{diagnostic ? 'Invalid or unsupported ' : nodes.length ? 'Valid ' : ''}{active.format.toUpperCase()}{/if}
      </span>
    </footer>
  </div>
</div>
<Palette bind:this={palette} commands={paletteCommands} context={commandContext} privateContext={() => Boolean(active.privateTab)} />
{#if dragging}<div class="drop-zone" aria-hidden="true">Drop a document</div>{/if}

<style>
  .workbench-area.map-hidden { display: none; }
  .map-loading { flex: 1; padding: 16px; color: var(--muted); }
  .document-tools button[aria-pressed='true'] { color: var(--accent); }
</style>
