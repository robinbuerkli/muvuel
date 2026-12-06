export interface Node {
  parent: number | null;
  next: number;
  depth: number;
  label: string;
  kind: 'object' | 'array' | 'string' | 'number' | 'boolean' | 'null';
  preview: string;
  children: number;
  entryStart: number;
  start: number;
  end: number;
  duplicate: boolean;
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

export function pointer(nodes: readonly Node[], index: number): string | null {
  const parts: string[] = [];
  for (let node = nodes[index]; node.parent !== null; node = nodes[node.parent]) {
    if (node.duplicate) return null;
    parts.push(node.label.replaceAll('~', '~0').replaceAll('/', '~1'));
  }
  return parts.reverse().map((part) => `/${part}`).join('');
}
