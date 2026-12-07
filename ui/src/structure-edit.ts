import type { Node } from './tree';

export type SourceEdit = { from: number; to: number; insert: string };
export type Operation = 'replace' | 'add' | 'rename' | 'remove';

export function structureEdit(source: string, nodes: readonly Node[], index: number, operation: Operation, key: string, value: string) {
  const node = nodes[index];
  const parent = node.parent === null ? undefined : nodes[node.parent];
  const edit = (from: number, to: number, insert = ''): SourceEdit => ({ from, to, insert });
  if (operation === 'replace' || operation === 'add') {
    value = value.trim();
    try { JSON.parse(value); }
    catch { throw new Error('Enter one valid JSON value.'); }
  }
  switch (operation) {
    case 'replace':
      return { edits: [edit(node.start, node.end, value)], selection: node.start };
    case 'rename': {
      if (parent?.kind !== 'object') throw new Error('Select an object member.');
      const colon = source.lastIndexOf(':', node.start - 1);
      const end = node.entryStart + source.slice(node.entryStart, colon).trimEnd().length;
      return { edits: [edit(node.entryStart, end, JSON.stringify(key))], selection: node.entryStart };
    }
    case 'add': {
      if (node.kind !== 'object' && node.kind !== 'array') throw new Error('Select an object or array.');
      const member = node.kind === 'object' ? JSON.stringify(key) + ': ' + value : value;
      let last = index;
      for (let child = index + 1; child < node.next; child = nodes[child].next) last = child;
      const at = node.children ? nodes[last].end : node.end - 1;
      return { edits: [edit(at, at, (node.children ? ', ' : '') + member)], selection: node.start };
    }
    case 'remove': {
      if (!parent || node.parent === null) throw new Error('Select an object member or array element.');
      const removal = edit(node.entryStart, node.end);
      if (parent.children === 1) return { edits: [removal], selection: parent.start };
      if (node.next < parent.next) {
        const comma = source.indexOf(',', node.end);
        return { edits: [removal, edit(comma, comma + 1)], selection: parent.start };
      }
      const comma = source.lastIndexOf(',', node.entryStart);
      return { edits: [edit(comma, comma + 1), removal], selection: parent.start };
    }
  }
}
