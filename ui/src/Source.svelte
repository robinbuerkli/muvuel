<script lang="ts">
  import { onMount } from 'svelte';
  import { defaultKeymap, history, historyKeymap, isolateHistory, redo, redoDepth, undo, undoDepth } from '@codemirror/commands';
  import { jsonLanguage } from '@codemirror/lang-json';
  import { xml } from '@codemirror/lang-xml';
  import type { PayloadFormat } from './payload';
  import { foldEffect, foldedRanges, foldGutter, foldInside, foldNodeProp, HighlightStyle, syntaxHighlighting, syntaxTree, unfoldEffect } from '@codemirror/language';
  import { EditorState } from '@codemirror/state';
  import { drawSelection, EditorView, highlightActiveLine, keymap, lineNumbers } from '@codemirror/view';
  import { tags } from '@lezer/highlight';

  type Fold = { from: number; to: number };
  const language = jsonLanguage.configure({
    props: [foldNodeProp.add({
      'Object Array': (node, state) => {
        const array = node.name === 'Array';
        const firstValue = node.firstChild?.nextSibling;
        const hasContent = array ? firstValue && firstValue.name !== ']' && !firstValue.type.isError : node.getChild('Property');
        const range = foldInside(node);
        return range && hasContent && node.lastChild?.name === (array ? ']' : '}')
          && state.doc.lineAt(range.from).number < state.doc.lineAt(range.to).number ? range : null;
      },
    })],
  });

  const colors = HighlightStyle.define([
    { tag: tags.propertyName, color: 'var(--key)' },
    { tag: [tags.tagName, tags.attributeName], color: 'var(--key)' },
    { tag: [tags.attributeValue, tags.character], color: 'var(--string)' },
    { tag: tags.comment, color: 'var(--muted)' },
    { tag: tags.string, color: 'var(--string)' },
    { tag: tags.number, color: 'var(--number)' },
    { tag: [tags.bool, tags.null], color: 'var(--literal)' },
    { tag: tags.punctuation, color: 'var(--muted)' },
  ]);

  let { source, cursor, format = 'json', hidden = false, readOnly = false, copyText, onEdit, canEdit, onMove, maxBytes, folds, onFolds }: {
    source: string;
    format?: PayloadFormat;
    hidden?: boolean;
    readOnly?: boolean;
    copyText?: (start: number, end: number) => string;
    cursor: number;
    onEdit: (source: string) => void;
    canEdit: (source: string) => boolean;
    onMove: (cursor: number) => void;
    maxBytes: number;
    folds: Fold[];
    onFolds: (folds: Fold[]) => void;
  } = $props();

  let host: HTMLDivElement;
  let editor: EditorView | undefined;
  let canUndo = $state(false);
  let canRedo = $state(false);
  let originalLines = '';
  let crlfOffsets: number[] = [];

  function rawOffset(offset: number) {
    let raw = offset;
    for (const match of source.matchAll(/\r\n/g)) {
      if (match.index >= raw) break;
      raw++;
    }
    return raw;
  }

  function foldsIn(state: EditorState, from: number, to: number) {
    const ranges: Fold[] = [];
    foldedRanges(state).between(from, to, (start, end) => {
      if (start < to && end > from) ranges.push({ from: start, to: end });
    });
    return ranges;
  }

  function toggleFold(view: EditorView) {
    const { state } = view;
    const at = state.selection.main.head;
    const folded = foldsIn(state, Math.max(0, at - 1), Math.min(state.doc.length, at + 1))
      .find(range => range.from <= at && at <= range.to);
    if (folded) {
      view.dispatch({ effects: unfoldEffect.of(folded) });
      return true;
    }
    const node = syntaxTree(state).resolveInner(at, 1).cursor();
    do {
      const range = node.type.prop(foldNodeProp)?.(node.node, state);
      if (range) {
        view.dispatch({ effects: foldEffect.of(range) });
        return true;
      }
    } while (node.parent());
    return false;
  }

  export function focus() { editor?.focus(); }

  export function hasHistory(direction: 'undo' | 'redo') { return direction === 'undo' ? canUndo : canRedo; }

  export function applyHistory(direction: 'undo' | 'redo') {
    if (editor) (direction === 'undo' ? undo : redo)(editor);
  }

  export function paste(text: string) {
    if (editor) editor.dispatch(editor.state.replaceSelection(text), { userEvent: 'input.paste' });
  }

  export function replaceSource(source: string) {
    if (!editor) return;
    const { doc, selection } = editor.state;
    editor.dispatch({
      changes: { from: 0, to: doc.length, insert: source },
      selection: { anchor: Math.min(selection.main.head, source.length) },
      annotations: isolateHistory.of('full')
    });
  }

  export function jump(start: number, end: number, focus = true) {
    if (!editor) return;
    const length = editor.state.doc.length;
    if (source.length !== length) {
      // CodeMirror normalizes CRLF while native spans refer to the original source.
      if (source !== originalLines) {
        originalLines = source;
        crlfOffsets = Array.from(source.matchAll(/\r\n/g), (match) => match.index);
      }
      const adjust = (offset: number) => {
        let low = 0;
        let high = crlfOffsets.length;
        while (low < high) {
          const middle = (low + high) >>> 1;
          if (crlfOffsets[middle] < offset) low = middle + 1;
          else high = middle;
        }
        return Math.min(offset - low, length);
      };
      start = adjust(start);
      end = adjust(end);
    }
    editor.dispatch({ selection: { anchor: start, head: end }, effects: [
      ...foldsIn(editor.state, start, end).map(range => unfoldEffect.of(range)),
      EditorView.scrollIntoView(start, { y: 'center' }),
    ] });
    if (focus) editor.focus();
  }

  onMount(() => {
    editor = new EditorView({
      parent: host,
      state: EditorState.create({
        doc: source,
        selection: { anchor: Math.min(cursor, source.length) },
        extensions: [
          lineNumbers(), highlightActiveLine(), drawSelection(), history(), format === 'xml' ? xml() : language,
          EditorState.readOnly.of(readOnly),
          EditorView.domEventHandlers({ copy(event, view) {
            const { from, to } = view.state.selection.main;
            if (!copyText || from === to || !event.clipboardData) return false;
            event.clipboardData.setData('text/plain', copyText(rawOffset(from), rawOffset(to)));
            return true;
          } }),
          format === 'json' ? foldGutter({ markerDOM(open) {
            const button = document.createElement('button');
            button.type = 'button';
            button.className = 'editor-fold source-fold-toggle';
            button.setAttribute('aria-label', open ? 'Collapse JSON block' : 'Expand JSON block');
            button.setAttribute('aria-expanded', String(open));
            button.addEventListener('click', () => editor?.focus());
            return button;
          } }) : [],
          syntaxHighlighting(colors),
          keymap.of([...(format === 'json' ? [{ key: 'Ctrl-Shift-[', mac: 'Cmd-Alt-[', run: toggleFold }] : []), ...defaultKeymap, ...historyKeymap]),
          EditorView.contentAttributes.of({ 'aria-label': 'Source editor', spellcheck: 'false' }),
          EditorState.transactionFilter.of((transaction) =>
            transaction.docChanged && transaction.newDoc.length > maxBytes / 3 && !canEdit(transaction.newDoc.toString())
              ? [] : transaction),
          EditorState.transactionExtender.of(transaction => {
            if (!transaction.docChanged) return null;
            const effects = [];
            for (const { from, to } of foldsIn(transaction.startState, 0, transaction.startState.doc.length)) {
              if (!transaction.changes.touchesRange(from - 1, to + 1)) continue;
              const mapped = { from: transaction.changes.mapPos(from, 1), to: transaction.changes.mapPos(to, -1) };
              const node = syntaxTree(transaction.state).resolveInner(mapped.from, -1).parent;
              const range = node?.type.prop(foldNodeProp)?.(node, transaction.state);
              if (range?.from !== mapped.from || range?.to !== mapped.to) effects.push(unfoldEffect.of(mapped));
            }
            return { effects };
          }),
          EditorView.updateListener.of((update) => {
            canUndo = undoDepth(update.state) > 0;
            canRedo = redoDepth(update.state) > 0;
            if (update.docChanged) onEdit(update.state.doc.toString());
            if (update.selectionSet) onMove(update.state.selection.main.head);
            if (foldedRanges(update.startState) !== foldedRanges(update.state)) {
              onFolds(foldsIn(update.state, 0, update.state.doc.length));
            }
          }),
        ],
      }),
    });
    editor.dom.querySelector('.cm-gutters')?.removeAttribute('aria-hidden');
    if (folds.length) editor.dispatch({ effects: folds.map(range => foldEffect.of(range)) });
    if (cursor) editor.dispatch({ effects: EditorView.scrollIntoView(Math.min(cursor, source.length)) });
    return () => {
      editor?.destroy();
      editor = undefined;
    };
  });
</script>

<div class="source-editor" {hidden} bind:this={host}></div>

<style>
  .source-editor :global(.cm-foldPlaceholder) { color: var(--muted); background: var(--source); border-color: var(--edge); }
</style>
