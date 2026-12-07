import { deepEqual, equal } from 'node:assert/strict';
import { test } from 'node:test';
import { sourceByteAt, sourcePieces, visibleFolds, type SourcePage } from '../src/source-page.ts';

function page(text: string, fields: Partial<SourcePage> = {}): SourcePage {
  return { text, start: 0, end: text.length, anchor: 0, highlight_end: null,
    previous: null, next: null, tokens: [], line: 1, continues_line: false, containers: [], hidden: [], ...fields };
}

test('folded pages keep the closing brace and the next original line number', () => {
  const text = '{\r\n  "long": "';
  const first = page(text, {
    next: 40, containers: [{ start: 0, close: 40, opening: 0 }],
    hidden: [{ from: 1, to: text.length, placeholder: 0 }],
  });
  const last = page('end"\r\n}\r\n', {
    line: 2, continues_line: true, hidden: [{ from: 0, to: 6, placeholder: null }],
  });
  const pieces = [
    ...sourcePieces(first, true, false),
    ...sourcePieces(last, false, false),
  ].flatMap(group => group.pieces);
  equal(pieces.map(piece => piece.type === 'text' ? piece.text : piece.type === 'placeholder' ? '…' : '').join(''), '{…}\r\n');
  deepEqual(pieces.flatMap(piece => piece.type === 'gutter' ? [piece.number] : []), [1, 4]);
  deepEqual(visibleFolds([[0, 40], [5, 12], [41, 50]]), [[0, 40], [41, 50]]);
});

test('syntax tokens and logical lines preserve one source highlight', () => {
  const text = '"a":\r\n  42';
  const groups = sourcePieces(page(text, { highlight_end: text.length, tokens: [[0, 3, 'key'], [8, 10, 'number']] }), true, true);
  const highlight = groups.find(group => group.anchor);
  equal(highlight?.highlight, true);
  equal(highlight?.pieces.flatMap(piece => piece.type === 'text' ? [piece.text] : []).join(''), text);
});

test('paged source selections map Unicode and formatted gaps to original bytes', () => {
  const raw = page('"🚀": 5', { start: 50 });
  equal(sourceByteAt(raw, 3), 55);
  const formatted = page('  "🚀": 5\n', { start: 50, source_segments: [[2, 7, 7], [8, 9, 15]] });
  equal(sourceByteAt(formatted, 0), 57);
  equal(sourceByteAt(formatted, 5), 62);
  equal(sourceByteAt(formatted, 8), 65);
  equal(sourceByteAt(formatted, 10), 66);
});
