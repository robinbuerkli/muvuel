import assert from 'node:assert/strict';
import { test } from 'node:test';
import { structureEdit, type Operation } from '../src/structure-edit.ts';
import type { Node } from '../src/tree.ts';

const source = '{\r\n  "dup": 1.00,\r\n  "dup": 2E+0,\r\n  "keep": 9007199254740993\r\n}';
const nodes: Node[] = [
  { parent: null, next: 4, depth: 0, label: 'root', kind: 'object',
    preview: '{3}', children: 3, entryStart: 0, start: 0, end: source.length, duplicate: false },
];
for (const [label, token] of [['dup', '1.00'], ['dup', '2E+0'], ['keep', '9007199254740993']]) {
  const start = source.indexOf(token);
  nodes.push({ parent: 0, next: nodes.length + 1, depth: 1, label, kind: 'number',
    preview: token, children: 0, entryStart: source.lastIndexOf('"', source.lastIndexOf('"', start) - 1),
    start, end: start + token.length, duplicate: label === 'dup' });
}

function edited(index: number, operation: Operation, name = '', value = '') {
  const { edits } = structureEdit(source, nodes, index, operation, name, value);
  return edits.reverse().reduce((text, edit) => text.slice(0, edit.from) + edit.insert + text.slice(edit.to), source);
}

test('Structure renames, replaces and removes the selected duplicate occurrence', () => {
  assert.equal(edited(2, 'rename', 'other'), source.replace('"dup": 2E+0', '"other": 2E+0'));
  assert.equal(edited(2, 'replace', '', '3.0e1'), source.replace('2E+0', '3.0e1'));
  assert.equal(edited(2, 'remove'), source.replace('"dup": 2E+0,', ''));
  assert.equal(edited(3, 'remove'), source.replace('2E+0,', '2E+0').replace('"keep": 9007199254740993', ''));
});

test('Structure inserts a member without rewriting the existing tokens or whitespace', () => {
  assert.equal(edited(0, 'add', 'more', '[false]'), source.replace('9007199254740993', '9007199254740993, "more": [false]'));
  assert.throws(() => edited(1, 'replace', '', 'Infinity'), /valid JSON value/);
});
