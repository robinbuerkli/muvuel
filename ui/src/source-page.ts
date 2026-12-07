export type SourceFold = [open: number, close: number];
export type SourceContainer = { start: number; close: number; opening: number };
export type SourcePage = {
  text: string;
  start: number;
  end: number;
  anchor: number;
  highlight_end: number | null;
  previous: number | null;
  next: number | null;
  tokens: [number, number, string][];
  line: number;
  continues_line: boolean;
  containers: SourceContainer[];
  hidden: { from: number; to: number; placeholder: number | null }[];
  insertions?: [number, number][];
  source_segments?: [number, number, number][];
};

export type SourcePiece =
  | { type: 'gutter'; number?: number; containers: SourceContainer[] }
  | { type: 'placeholder'; open: number }
  | { type: 'text'; from: number; text: string; syntax?: string; highlight: boolean; anchor: boolean; inserted?: boolean };

export type SourceGroup = { highlight: boolean; anchor: boolean; pieces: SourcePiece[] };

export function sourceByteAt(page: SourcePage, offset: number): number {
  const segments = page.source_segments;
  let low = 0;
  let high = segments?.length ?? 0;
  while (segments && low < high) {
    const middle = (low + high) >>> 1;
    if (segments[middle][0] <= offset) low = middle + 1;
    else high = middle;
  }
  const [display, end, byte] = segments?.[Math.max(0, low - 1)] ?? [0, page.text.length, 0];
  return page.start + byte + new TextEncoder().encode(page.text.slice(display, Math.max(display, Math.min(end, offset)))).length;
}

export function visibleFolds(folds: SourceFold[]) {
  const visible: SourceFold[] = [];
  for (const fold of folds) {
    if (fold[0] > (visible.at(-1)?.[1] ?? -1)) visible.push(fold);
  }
  return visible;
}

export function sourcePieces(page: SourcePage, first: boolean, selected: boolean) {
  const pieces: SourcePiece[] = [];
  const { text, tokens, hidden, containers } = page;
  let pos = 0;
  let line = page.line;
  let containerIndex = 0;
  let hiddenIndex = 0;
  let tokenIndex = 0;
  let insertionIndex = 0;
  let newline = text.indexOf('\n');
  let prefix = true;
  let showNumber = first || !page.continues_line;
  const start = selected ? page.anchor : page.highlight_end !== null ? 0 : -1;
  const end = page.highlight_end !== null && (!selected || page.highlight_end > start)
    ? page.highlight_end : Math.min(text.length, start + ((text.codePointAt(start) ?? 0) > 0xffff ? 2 : 1));

  while (pos <= text.length) {
    const skip = hidden[hiddenIndex];
    if (prefix && (!skip || skip.from > pos)) {
      const controls: SourceContainer[] = [];
      let fold = hiddenIndex;
      while (containerIndex < containers.length && (newline < 0 || containers[containerIndex].opening < newline)) {
        const container = containers[containerIndex++];
        while (hidden[fold] && hidden[fold].to <= container.opening) fold++;
        if (container.opening >= pos && (!hidden[fold] || container.opening < hidden[fold].from)) controls.push(container);
      }
      if (showNumber || controls.length) pieces.push({ type: 'gutter', number: showNumber ? line : undefined, containers: controls });
      prefix = false;
    }
    if (skip?.from === pos) {
      if (skip.placeholder !== null) pieces.push({ type: 'placeholder', open: skip.placeholder });
      hiddenIndex++;
      pos = skip.to;
      prefix = false;
      while (newline >= 0 && newline < pos) {
        line++;
        newline = text.indexOf('\n', newline + 1);
      }
      continue;
    }
    if (pos === text.length) {
      if (selected && pos === start) pieces.push({ type: 'text', from: pos, text: '', highlight: true, anchor: true });
      break;
    }
    while (tokenIndex < tokens.length && tokens[tokenIndex][1] <= pos) tokenIndex++;
    const token = tokens[tokenIndex];
    const syntax = token && token[0] <= pos ? token[2] : undefined;
    while (page.insertions?.[insertionIndex] && page.insertions[insertionIndex][1] <= pos) insertionIndex++;
    const insertion = page.insertions?.[insertionIndex];
    const inserted = Boolean(insertion && insertion[0] <= pos);
    const next = Math.min(text.length, newline < 0 ? Infinity : newline + 1, skip?.from ?? Infinity,
      token ? (syntax ? token[1] : token[0]) : Infinity, insertion ? insertion[inserted ? 1 : 0] : Infinity,
      start > pos ? start : Infinity, end > pos ? end : Infinity);
    pieces.push({ type: 'text', from: pos, text: text.slice(pos, next), syntax, highlight: pos >= start && pos < end && start >= 0, anchor: selected && pos === start, inserted });
    pos = next;
    if (pos === newline + 1) {
      line++;
      newline = text.indexOf('\n', pos);
      prefix = pos < text.length || page.next === null;
      showNumber = true;
    }
  }
  const groups: SourceGroup[] = [];
  for (const piece of pieces) {
    const previous = groups.at(-1);
    const highlight = piece.type === 'text' ? piece.highlight : (previous?.highlight ?? false);
    const anchor = piece.type === 'text' && piece.anchor;
    if (previous?.highlight === highlight && !anchor) previous.pieces.push(piece);
    else groups.push({ highlight, anchor, pieces: [piece] });
  }
  return groups;
}
