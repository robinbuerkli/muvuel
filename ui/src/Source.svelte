<script lang="ts">
  import { onMount } from 'svelte';
  import { defaultKeymap, history, historyKeymap, isolateHistory, redo, redoDepth, undo, undoDepth } from '@codemirror/commands';
  import { json } from '@codemirror/lang-json';
  import { HighlightStyle, syntaxHighlighting } from '@codemirror/language';
  import { EditorState } from '@codemirror/state';
  import { drawSelection, EditorView, highlightActiveLine, keymap, lineNumbers } from '@codemirror/view';
  import { tags } from '@lezer/highlight';

  const colors = HighlightStyle.define([
    { tag: tags.propertyName, color: 'var(--text)' },
    { tag: tags.string, color: 'var(--green)' },
    { tag: tags.number, color: 'var(--accent)' },
    { tag: tags.bool, color: 'var(--blue)' },
    { tag: tags.null, color: 'var(--rose)' },
    { tag: tags.punctuation, color: 'var(--subtle)' },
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

  export function jump(start: number, end: number) {
    if (!editor) return;
    editor.dispatch({ selection: { anchor: start, head: end }, effects: EditorView.scrollIntoView(start, { y: 'center' }) });
    editor.focus();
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
