<script lang="ts">
  import { onMount } from 'svelte';
  import { defaultKeymap, history, historyKeymap, isolateHistory, redo, redoDepth, undo, undoDepth } from '@codemirror/commands';
  import { json } from '@codemirror/lang-json';
  import { HighlightStyle, syntaxHighlighting } from '@codemirror/language';
  import { EditorState } from '@codemirror/state';
  import { drawSelection, EditorView, highlightActiveLine, keymap, lineNumbers } from '@codemirror/view';
  import { tags } from '@lezer/highlight';

  const colors = HighlightStyle.define([
    { tag: tags.propertyName, color: 'var(--key)' },
    { tag: tags.string, color: 'var(--string)' },
    { tag: tags.number, color: 'var(--number)' },
    { tag: [tags.bool, tags.null], color: 'var(--literal)' },
    { tag: tags.punctuation, color: 'var(--muted)' },
  ]);

  let { source, cursor, onEdit, canEdit, onMove, maxBytes }: {
    source: string;
    cursor: number;
    onEdit: (source: string) => void;
    canEdit: (source: string) => boolean;
    onMove: (cursor: number) => void;
    maxBytes: number;
  } = $props();

  let host: HTMLDivElement;
  let editor: EditorView | undefined;
  let canUndo = $state(false);
  let canRedo = $state(false);
  let originalLines = '';
  let crlfOffsets: number[] = [];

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
    editor.dispatch({ selection: { anchor: start, head: end }, effects: EditorView.scrollIntoView(start, { y: 'center' }) });
    if (focus) editor.focus();
  }

  onMount(() => {
    editor = new EditorView({
      parent: host,
      state: EditorState.create({
        doc: source,
        selection: { anchor: Math.min(cursor, source.length) },
        extensions: [
          lineNumbers(), highlightActiveLine(), drawSelection(), history(), json(),
          syntaxHighlighting(colors),
          keymap.of([...defaultKeymap, ...historyKeymap]),
          EditorView.contentAttributes.of({ 'aria-label': 'JSON source', spellcheck: 'false' }),
          EditorState.transactionFilter.of((transaction) =>
            transaction.docChanged && transaction.newDoc.length > maxBytes / 3 && !canEdit(transaction.newDoc.toString())
              ? [] : transaction),
          EditorView.updateListener.of((update) => {
            canUndo = undoDepth(update.state) > 0;
            canRedo = redoDepth(update.state) > 0;
            if (update.docChanged) onEdit(update.state.doc.toString());
            if (update.selectionSet) onMove(update.state.selection.main.head);
          }),
        ],
      }),
    });
    if (cursor) editor.dispatch({ effects: EditorView.scrollIntoView(Math.min(cursor, source.length)) });
    return () => {
      editor?.destroy();
      editor = undefined;
    };
  });
</script>

<div class="source-editor" bind:this={host}></div>
