export type PayloadFormat = 'json' | 'xml';

export function detectFormat(title: string, source: string): PayloadFormat {
  return /\.xml$/i.test(title) || /^<(?:[?!]|[_\p{L}])/u.test(source.slice(0, 4096).trimStart()) ? 'xml' : 'json';
}

export function xmlPreview(source: string, layout: [number, number][]) {
  let text = '';
  let cursor = 0;
  const shifts: { original: number; display: number; length: number }[] = [];
  for (const [original, depth] of layout) {
    text += source.slice(cursor, original);
    const indentation = '\n' + ' '.repeat(depth * 2);
    shifts.push({ original, display: text.length, length: indentation.length });
    text += indentation;
    cursor = original;
  }
  text += source.slice(cursor);
  return {
    text,
    displayAt(offset: number, edge: 'start' | 'end' = 'start') {
      let result = offset;
      for (const shift of shifts) {
        if (shift.original > offset || (edge === 'end' && shift.original === offset)) break;
        result += shift.length;
      }
      return result;
    },
    originalAt(offset: number) {
      let result = offset;
      for (const shift of shifts) {
        if (shift.display >= offset) break;
        result -= Math.min(shift.length, offset - shift.display);
      }
      return result;
    },
  };
}
