import assert from 'node:assert/strict';
import { test } from 'node:test';
import { nodeAt, pointer, visibleRows, type Node } from '../src/tree.ts';

const nodes: Node[] = [
  { parent: null, next: 4, depth: 0, label: 'root', kind: 'object', preview: '{2}', children: 2, entryStart: 0, start: 0, end: 24, duplicate: false },
  { parent: 0, next: 3, depth: 1, label: 'a/b', kind: 'object', preview: '{1}', children: 1, entryStart: 1, start: 7, end: 15, duplicate: false },
  { parent: 1, next: 3, depth: 2, label: '~', kind: 'number', preview: '1', children: 0, entryStart: 8, start: 12, end: 13, duplicate: false },
  { parent: 0, next: 4, depth: 1, label: 'x', kind: 'null', preview: 'null', children: 0, entryStart: 16, start: 20, end: 24, duplicate: false },
];

test('navigation skips collapsed subtrees', () => {
  assert.deepEqual(visibleRows(nodes, [0]), [0, 1, 3]);
  assert.deepEqual(visibleRows(nodes, [0, 1]), [0, 1, 2, 3]);
  assert.deepEqual(visibleRows(nodes, [1]), [0]);
});

test('pointers escape keys and report ambiguity anywhere on the route', () => {
  assert.equal(pointer(nodes, 0), '');
  assert.equal(pointer(nodes, 2), '/a~1b/~0');
  const duplicate = nodes.map((node, index) => ({ ...node, duplicate: index === 1 }));
  assert.equal(pointer(duplicate, 2), null);
});

test('original source offsets resolve keys, values, and their containing branches', () => {
  assert.equal(nodeAt(nodes, 8), 2);
  assert.equal(nodeAt(nodes, 12), 2);
  assert.equal(nodeAt(nodes, 13), 1);
  assert.equal(nodeAt(nodes, 15), 0);
  assert.equal(nodeAt(nodes, 24), undefined);
});
