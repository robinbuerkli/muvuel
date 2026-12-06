import assert from 'node:assert/strict';
import test from 'node:test';
import { rankCommands, type Command } from '../src/commands.ts';

const commands: Command[] = [
  { id: 'value', label: 'Copy JSON Value', run() {} },
  { id: 'pointer', label: 'Copy JSON Pointer', aliases: ['copy path'], run() {} },
  { id: 'format', label: 'Format JSON', aliases: ['pretty'], disabled: () => 'Editable draft required.', run() {} },
  { id: 'save', label: 'Save Formatted Copy', aliases: ['format read-only'], run() {} },
];
const ids = (query: string, recent?: string[]) => rankCommands(commands, query, recent).map(({ command }) => command.id);

test('ranks exact aliases, case-insensitive words, and abbreviations', () => {
  assert.equal(ids(' COPY PATH ')[0], 'pointer');
  assert.equal(ids('cjp')[0], 'pointer');
  assert.deepEqual(ids('copy json'), ['value', 'pointer']);
  assert.deepEqual(ids('no match anywhere'), []);
});

test('offers available actions first and ranks recent actions for an empty query', () => {
  assert.deepEqual(ids('format'), ['save', 'format']);
  assert.equal(rankCommands(commands, 'pretty')[0].reason, 'Editable draft required.');
  assert.deepEqual(ids('', ['save', 'pointer']), ['save', 'pointer', 'value']);
});
