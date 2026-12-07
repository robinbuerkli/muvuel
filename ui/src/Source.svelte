<script lang="ts">
  import { onMount, tick, untrack } from 'svelte';
  import { defaultKeymap, history, historyKeymap, invertedEffects, isolateHistory, redo, redoDepth, undo, undoDepth } from '@codemirror/commands';
  import { jsonLanguage } from '@codemirror/lang-json';
  import { xml } from '@codemirror/lang-xml';
  import type { PayloadFormat } from './payload';
  import { foldEffect, foldedRanges, foldGutter, foldInside, foldNodeProp, HighlightStyle, syntaxHighlighting, syntaxTree, unfoldEffect } from '@codemirror/language';
  import { EditorState, StateEffect, type ChangeSet } from '@codemirror/state';
  import type { SourceEdit } from './structure-edit';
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

  let { id, resume, remember, initialRange, visible = true, source, cursor, format = 'json', hidden = false, readOnly = false, copyText, onEdit, canEdit, onMove, onSelection, maxBytes, folds, onFolds }: {
    id?: number;
    resume?: () => number | undefined;
    remember?: (id: number, y: number) => void;
    initialRange?: [number, number];
    visible?: boolean;
    source: string;
    format?: PayloadFormat;
    hidden?: boolean;
    readOnly?: boolean;
    copyText?: (start: number, end: number) => string;
    cursor: number;
    onEdit: (source: string) => void;
    canEdit: (source: string) => boolean;
    onMove: (cursor: number) => void;
    onSelection?: (start: number, end: number) => void;
    maxBytes: number;
    folds: Fold[];
    onFolds: (folds: Fold[]) => void;
  } = $props();

  let host: HTMLDivElement;
  let editor: EditorView | undefined;
  let canUndo = $state(false);
  let canRedo = $state(false);
  let scrollElement = $state<HTMLElement>();
  let originalLines = '';
  let crlfOffsets: number[] = [];
  let originalText = '';
  const rawInsertions = StateEffect.define<string[]>();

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
      selection: { anchor: Math.min(selection.main.head, editor.state.toText(source).length) },
      effects: rawInsertions.of([source]),
      annotations: isolateHistory.of('full')
    });
  }

  let jumping = false;

  function lineOffsets() {
    if (originalText !== originalLines) {
      originalLines = originalText;
      crlfOffsets = Array.from(originalText.matchAll(/\r\n/g), (match) => match.index);
    }
    return crlfOffsets;
  }

  function originalOffset(offset: number) {
    const lines = lineOffsets();
    let low = 0;
    let high = lines.length;
    while (low < high) {
      const middle = (low + high) >>> 1;
      if (lines[middle] - middle < offset) low = middle + 1;
      else high = middle;
    }
    return offset + low;
  }

  function editorOffset(offset: number) {
    const lines = lineOffsets();
    let low = 0;
    let high = lines.length;
    while (low < high) {
      const middle = (low + high) >>> 1;
      if (lines[middle] < offset) low = middle + 1;
      else high = middle;
    }
    return offset - low;
  }

  function originalAfter(changes: ChangeSet, effects: readonly StateEffect<unknown>[]) {
    const inserts = effects.flatMap(effect => effect.is(rawInsertions) ? effect.value : []);
    let rest = 0;
    let change = 0;
    let text = '';
    changes.iterChanges((from, to, _start, _end, inserted) => {
      const start = originalOffset(from);
      text += originalText.slice(rest, start) + (inserts[change++] ?? inserted.toString());
      rest = originalOffset(to);
    }, true);
    return text + originalText.slice(rest);
  }

  export function applySourceEdits(edits: SourceEdit[], selection: number) {
    if (!editor || readOnly) return false;
    const before = editor.state.doc;
    editor.dispatch({
      changes: edits.map(({ from, to, insert }) => ({ from: editorOffset(from), to: editorOffset(to), insert })),
      selection: { anchor: editorOffset(selection) },
      effects: rawInsertions.of(edits.map(edit => edit.insert)),
      annotations: isolateHistory.of('full'),
    });
    return editor.state.doc !== before;
  }

  export function jump(start: number, end: number, focus = true) {
    if (!editor) return;
    const length = editor.state.doc.length;
    start = Math.min(editorOffset(start), length);
    end = Math.min(editorOffset(end), length);
    jumping = true;
    try {
      editor.dispatch({ selection: { anchor: start, head: end }, effects: [
        ...foldsIn(editor.state, start, end).map(range => unfoldEffect.of(range)),
        EditorView.scrollIntoView(start, { y: 'center' }),
      ] });
    } finally {
      jumping = false;
    }
    if (focus) editor.focus();
  }

  onMount(() => {
    originalText = source;
    const length = editorOffset(source.length);
    const [from, to] = initialRange?.map(editorOffset) ?? [cursor, cursor];
    editor = new EditorView({
      parent: host,
      state: EditorState.create({
        doc: source,
        selection: { anchor: Math.min(from, length), head: Math.min(to, length) },
        extensions: [
          lineNumbers(), highlightActiveLine(), drawSelection(), history(), format === 'xml' ? xml() : language,
          EditorState.readOnly.of(readOnly),
          EditorView.domEventHandlers({ copy(event, view) {
            const { from, to } = view.state.selection.main;
            if (!copyText || from === to || !event.clipboardData) return false;
            event.clipboardData.setData('text/plain', copyText(originalOffset(from), originalOffset(to)));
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
            transaction.docChanged && transaction.newDoc.length > maxBytes / 3 && !canEdit(originalAfter(transaction.changes, transaction.effects))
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
          invertedEffects.of((transaction) => {
            if (!transaction.docChanged || !transaction.effects.some(effect => effect.is(rawInsertions))) return [];
            const original: string[] = [];
            transaction.changes.iterChanges((from, to) => {
              original.push(originalText.slice(originalOffset(from), originalOffset(to)));
            }, true);
            return [rawInsertions.of(original)];
          }),
          EditorView.updateListener.of((update) => {
            canUndo = undoDepth(update.state) > 0;
            canRedo = redoDepth(update.state) > 0;
            if (update.docChanged) {
              originalText = originalAfter(update.changes, update.transactions.flatMap(transaction => transaction.effects));
              onEdit(originalText);
            }
            if (update.selectionSet || update.docChanged) {
              const { from, to, head } = update.state.selection.main;
              onMove(head);
              if (!jumping) onSelection?.(originalOffset(from), originalOffset(to));
            }
            if (foldedRanges(update.startState) !== foldedRanges(update.state)) {
              onFolds(foldsIn(update.state, 0, update.state.doc.length));
            }
          }),
        ],
      }),
    });
    editor.dom.querySelector('.cm-gutters')?.removeAttribute('aria-hidden');
    if (folds.length) editor.dispatch({ effects: folds.map(range => foldEffect.of(range)) });
    if (resume?.() === undefined && cursor) editor.dispatch({ effects: EditorView.scrollIntoView(Math.min(cursor, editor.state.doc.length)) });
    const owner = id;
    const element = editor.scrollDOM;
    scrollElement = element;
    const rememberScroll = () => { if (owner !== undefined && !hidden && visible) remember?.(owner, element.scrollTop); };
    element.addEventListener('scroll', rememberScroll);
    return () => {
      element.removeEventListener('scroll', rememberScroll);
      editor?.destroy();
      editor = undefined;
    };
  });

  $effect(() => {
    const element = scrollElement;
    if (!element || !visible || hidden) return;
    const saved = untrack(() => resume?.());
    if (saved === undefined) return;
    void tick().then(() => { if (element === scrollElement && visible && !hidden) element.scrollTop = saved; });
  });
</script>

<div class="source-editor" {hidden} bind:this={host}></div>

<style>
  .source-editor :global(.cm-foldPlaceholder) { color: var(--muted); background: var(--source); border-color: var(--edge); }
</style>
