export interface Node {
  parent: number | null;
  next: number;
  depth: number;
  label: string;
  kind: 'object' | 'array' | 'string' | 'number' | 'boolean' | 'null' | 'document' | 'element' | 'attribute' | 'text' | 'cdata' | 'comment' | 'instruction';
  preview: string;
  children: number;
  entryStart: number;
  start: number;
  end: number;
  duplicate: boolean;
  path?: string;
  records?: number;
}

export interface Breadcrumb {
  id: number;
  label: string;
  position: number;
  duplicate: boolean;
}

export function nodeAt(nodes: readonly Node[], position: number): number | undefined {
  let low = 0;
  let high = nodes.length;
  while (low < high) {
    const middle = (low + high) >>> 1;
    if (nodes[middle].entryStart <= position) low = middle + 1;
    else high = middle;
  }
  for (let index: number | null = low > 0 ? low - 1 : null; index !== null; index = nodes[index].parent) {
    if (position < nodes[index].end) return index;
  }
}

function pointerSegment(label: string) {
  return label.replaceAll('~', '~0').replaceAll('/', '~1');
}

export function draftBreadcrumbs(nodes: readonly Node[], index: number, format: 'json' | 'xml'): Breadcrumb[] {
  const items: Breadcrumb[] = [];
  for (let id: number | null = index; id !== null; id = nodes[id].parent) {
    const node: Node = nodes[id];
    items.push({ id, label: node.parent === null ? '' : format === 'xml' ? node.path ?? node.label : pointerSegment(node.label),
      position: 0, duplicate: node.duplicate });
  }
  return items.reverse();
}

export function xmlPath(nodes: readonly Node[], index: number): string {
  const parts: string[] = [];
  for (let node = nodes[index]; node.parent !== null; node = nodes[node.parent]) {
    if (node.path) parts.push(node.path);
  }
  return '/' + parts.reverse().join('/');
}

export function visibleRows(nodes: readonly Node[], expanded: readonly number[]): number[] {
  const open = new Set(expanded);
  const rows: number[] = [];
  for (let index = 0; index < nodes.length;) {
    rows.push(index);
    index = open.has(index) ? index + 1 : nodes[index].next;
  }
  return rows;
}

export function pointer(nodes: readonly Node[], index: number, allowDuplicate = false): string | null {
  const parts: string[] = [];
  for (let node = nodes[index]; node.parent !== null; node = nodes[node.parent]) {
    if (node.duplicate && !allowDuplicate) return null;
    parts.push(pointerSegment(node.label));
  }
  return parts.reverse().map((part) => `/${part}`).join('');
}
