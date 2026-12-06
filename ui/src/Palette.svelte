<script lang="ts">
  import { tick } from 'svelte';
  import { rankCommands, type Command } from './commands';

  let { commands, context, privateContext }: { commands: Command[]; context: () => string; privateContext: () => boolean } = $props();
  let dialog: HTMLDialogElement;
  let search = $state<HTMLInputElement>();
  let opened = $state(false);
  let query = $state('');
  let picker = $state<Command>();
  let selection = $state<string>();
  let message = $state('');
  let recent = $state<string[]>([]);
  let composing = false;
  let invoker: HTMLElement | null;
  let target: string;

  const results = $derived(opened ? rankCommands(picker?.pick?.() ?? commands, query, picker || privateContext() ? [] : recent) : []);
  const enabled = $derived(results.filter((entry) => !entry.reason));
  const selected = $derived(enabled.find((entry) => entry.command.id === selection) ?? enabled[0]);
  const searchLabel = $derived(picker?.id === 'switch-tab' ? 'Search open tabs' : picker ? 'Search ' + picker.label.replace(/…$/u, '') : 'Search commands');

  export function isOpen() { return opened; }

  export function open(command?: Command) {
    if (opened) return;
    invoker = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    target = context();
    picker = command;
    opened = true;
    dialog.showModal();
    void tick().then(() => { if (opened) search?.focus(); });
  }

  function reset() {
    query = '';
    selection = undefined;
    message = '';
    composing = false;
  }

  function close() {
    opened = false;
    picker = undefined;
    reset();
    dialog.close();
    if (invoker?.isConnected && invoker.getClientRects().length) invoker.focus();
    else document.querySelector<HTMLElement>('.tab-label[aria-current]')?.focus();
  }

  function cancel(event: Event) {
    event.preventDefault();
    if (composing) return;
    if (!picker) { close(); return; }
    picker = undefined;
    target = context();
    reset();
    search?.focus();
  }

  function execute(command: Command) {
    if (!opened) return;
    const current = context();
    if (target !== current) {
      target = current;
      selection = undefined;
      message = 'The command target changed. Choose again.';
      return;
    }
    const reason = command.disabled?.();
    if (reason) { message = reason; return; }
    if (command.pick) {
      picker = command;
      reset();
      search?.focus();
      return;
    }
    const id = picker?.id ?? command.id;
    if (!privateContext() && !picker?.privateTarget && !command.privateTarget) {
      recent = [id, ...recent.filter((item) => item !== id)].slice(0, 5);
    }
    close();
    command.run();
  }

  function keydown(event: KeyboardEvent) {
    if (event.isComposing || composing || event.defaultPrevented) return;
    if (event.key === 'Enter') {
      event.preventDefault();
      if (!event.repeat && selected) execute(selected.command);
    } else if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
      event.preventDefault();
      if (!selected) return;
      const direction = event.key === 'ArrowDown' ? 1 : -1;
      const position = (enabled.indexOf(selected) + direction + enabled.length) % enabled.length;
      target = context();
      selection = enabled[position].command.id;
      document.getElementById(`command-${selection}`)?.scrollIntoView({ block: 'nearest' });
    }
  }

  function searchFor(event: Event & { currentTarget: HTMLInputElement }) {
    query = event.currentTarget.value;
    target = context();
    selection = undefined;
    message = '';
    document.getElementById('command-results')?.scrollTo(0, 0);
  }
</script>

<dialog bind:this={dialog} aria-labelledby="palette-title" oncancel={cancel}>
  {#if opened}
    <div class="palette-head">
      <h2 id="palette-title">{picker?.label ?? 'Command palette'}</h2>
      <button type="button" onclick={cancel}>{picker ? 'Back' : 'Close'}<kbd>Esc</kbd></button>
    </div>
    <input bind:this={search} role="combobox" aria-label={searchLabel} aria-expanded="true"
      aria-controls="command-results" aria-autocomplete="list" aria-activedescendant={selected ? `command-${selected.command.id}` : undefined}
      placeholder={searchLabel} autocomplete="off" spellcheck="false"
      value={query} oninput={searchFor}
      onkeydown={keydown} oncompositionstart={() => composing = true} oncompositionend={() => composing = false} />
    {#if message}<p class="message" role="status">{message}</p>{/if}
    <div id="command-results" role="listbox" aria-label={picker?.label ?? 'Commands'}>
      {#each results as { command, reason } (command.id)}
        <div role="option" id={`command-${command.id}`} aria-selected={selected?.command.id === command.id}
          aria-disabled={Boolean(reason)} tabindex="-1" onmousedown={(event) => event.preventDefault()}
          onclick={() => execute(command)} onkeydown={(event) => { if (event.key === 'Enter' && !event.repeat) execute(command); }}>
          <span>{command.label}{#if reason}<small>{reason}</small>{/if}</span>
          {#if command.shortcut}<kbd>{command.shortcut}</kbd>{/if}
        </div>
      {/each}
    </div>
    {#if !results.length}<p class="message" role="status">{picker?.id === 'switch-tab' ? 'No matching tabs' : picker ? 'No matches' : 'No matching commands'}</p>{/if}
    <div class="palette-keys" aria-hidden="true"><span><kbd>↑</kbd> <kbd>↓</kbd> Navigate</span><span><kbd>↵</kbd> Select</span></div>
  {/if}
</dialog>

<style>
  dialog { width: min(552px, calc(100vw - 24px)); max-height: calc(100dvh - 32px); margin: min(10vh, 72px) auto auto; padding: 0; overflow: auto; color: var(--text); background: var(--panel); border: 1px solid var(--edge); border-radius: calc(var(--radius) + 4px); box-shadow: 0 12px 36px var(--shadow); }
  dialog::backdrop { background: var(--backdrop); }
  .palette-head { display: flex; align-items: center; justify-content: space-between; padding: 8px 12px 4px; }
  .palette-head button { background: transparent; border-color: transparent; color: var(--subtle); font-size: 12px; }
  input { display: block; width: calc(100% - 24px); margin: 0 12px 8px; padding: 8px 12px; font: inherit; color: var(--text); background: var(--source); border: 1px solid var(--edge); border-radius: var(--radius); }
  input::placeholder { color: var(--muted); }
  [role='listbox'] { max-height: min(320px, 48vh); overflow: auto; margin: 0 8px 8px; }
  [role='option'] { display: flex; align-items: center; justify-content: space-between; gap: 12px; min-height: 36px; padding: 8px 12px; cursor: pointer; overflow-wrap: anywhere; border-radius: var(--radius); }
  [role='option']:not([aria-disabled='true']):hover { background: var(--hover); }
  [aria-selected='true'], [aria-selected='true']:hover { background: var(--selection); box-shadow: inset 2px 0 var(--accent); }
  [aria-disabled='true'] { color: var(--subtle); cursor: default; }
  small { display: block; color: var(--subtle); }
  button kbd { margin-inline-start: 8px; }
  .message { margin: 8px 12px; color: var(--subtle); }
  .palette-keys { display: flex; justify-content: flex-end; gap: 12px; padding: 8px 12px; border-top: 1px solid var(--line); color: var(--subtle); font-size: 11px; }
</style>
