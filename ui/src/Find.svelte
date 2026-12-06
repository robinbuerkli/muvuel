<script module lang="ts">
  export type FindOptions = { term: string; scope: 'both' | 'keys' | 'values' | 'source'; caseSensitive: boolean; regex: boolean };
  export type FindTarget = { node: number; scope: number; offset: number; records: number | null };
</script>

<script lang="ts">
  import { onDestroy, tick, untrack } from 'svelte';
  import { analyze } from './analysis';

  type Result = { matches: [number, number][]; targets: (FindTarget | null)[]; partial: boolean; raw: boolean; continuation: number | null };
  let { id, source, ready, diskOnly, saved, save, reveal, dismiss }: {
    id: number;
    source?: string;
    ready: boolean;
    diskOnly: boolean;
    saved?: FindOptions;
    save: (options: FindOptions) => void;
    reveal: (range: [number, number], target?: FindTarget | null) => void;
    dismiss: () => void;
  } = $props();

  const initial = untrack(() => saved);
  let term = $state(initial?.term ?? '');
  let scope = $state<FindOptions['scope']>(initial?.scope ?? 'both');
  let caseSensitive = $state(initial?.caseSensitive ?? false);
  let regex = $state(initial?.regex ?? false);
  let visible = $state(false);
  let input = $state<HTMLInputElement>();
  let form = $state<HTMLFormElement>();
  let matches = $state.raw<Result>();
  let index = $state(-1);
  let pending = $state(false);
  let message = $state('');
  let running: ReturnType<typeof analyze<Result>> | undefined;
  let searched = false;

  export async function open() {
    if (!visible) {
      visible = true;
      if (term && ready && !matches && !pending) void search();
    }
    await tick();
    input?.focus();
    input?.select();
  }

  function invalidate() {
    running?.cancel();
    running = undefined;
    pending = false;
    matches = undefined;
    index = -1;
    message = '';
  }

  export function matchUnavailable() {
    if (!visible || !matches?.matches.length) return 'Run Find to get matches.';
    return undefined;
  }

  export function move(direction: number) {
    if (matchUnavailable() || !matches) return;
    const count = matches.matches.length;
    const next = index < 0 ? (direction > 0 ? 0 : count - 1) : index + direction;
    index = matches.partial ? Math.max(0, Math.min(next, count - 1)) : (next + count) % count;
    reveal(matches.matches[index], matches.targets?.[index]);
  }

  export function cancelUnavailable() { return pending ? undefined : 'No search is running.'; }

  export function cancel() {
    if (!pending) return;
    invalidate();
    message = 'Search cancelled';
  }

  function close() {
    cancel();
    visible = false;
    dismiss();
  }

  async function search(from?: number) {
    if (!visible || !term || !ready) return;
    invalidate();
    const options = { term, scope: diskOnly ? 'source' : scope, caseSensitive, regex: !diskOnly && regex } satisfies FindOptions;
    save(options);
    searched = true;
    pending = true;
    const submittedSource = source;
    const job = analyze<Result>('find_in_document', { id, source: submittedSource, options, from });
    running = job;
    try {
      const result = await job.promise;
      if (running !== job || source !== submittedSource) return;
      if (result) {
        matches = result;
        move(1);
      } else message = 'Search cancelled';
    } catch (error) {
      if (running === job) message = String(error);
    } finally {
      if (running === job) {
        running = undefined;
        pending = false;
      }
    }
  }

  $effect(() => {
    // Changes to the source invalidate the query before any previous job can reveal a match.
    const draft = source;
    return untrack(() => {
      invalidate();
      if (draft === undefined || !visible || !searched) return;
      const timer = setTimeout(() => void search(), 180);
      return () => clearTimeout(timer);
    });
  });

  $effect(() => {
    if (ready) untrack(() => {
      if (visible && term && !searched && !pending) void search();
    });
  });

  onDestroy(() => {
    running?.cancel();
    running = undefined;
  });

  function keydown(event: KeyboardEvent) {
    if (event.defaultPrevented || event.isComposing || !(event.target instanceof Node) || !form?.contains(event.target)) return;
    if (event.key === 'Escape') {
      event.preventDefault();
      close();
    } else if (event.key === 'Enter' && event.target === input && (matches || event.shiftKey)) {
      event.preventDefault();
      if (matches) move(event.shiftKey ? -1 : 1);
      else void search();
    }
  }
</script>

<svelte:window onkeydown={keydown} />
{#if visible}
  <form bind:this={form} class="analysis-toolbar find-bar" role="search" aria-label="Find in document"
    onsubmit={(event) => { event.preventDefault(); void search(); }}>
    <input bind:this={input} bind:value={term} oninput={invalidate} type="text" aria-label="Find text"
      placeholder="Find in document" autocomplete="off" spellcheck="false" maxlength="512" />
    {#if !diskOnly}<select value={scope} onchange={(event) => { scope = event.currentTarget.value as FindOptions['scope']; invalidate(); }}
      aria-label="Search scope">
      <option value="both">Keys and values</option><option value="keys">Keys</option><option value="values">Values</option><option value="source">Raw source</option>
    </select>{/if}
    <button type="button" aria-label="Match case" title="Match case" aria-pressed={caseSensitive}
      onclick={() => { caseSensitive = !caseSensitive; invalidate(); }}>Aa</button>
    {#if !diskOnly}<button type="button" aria-label="Regular expression" title="Regular expression" aria-pressed={regex}
      onclick={() => { regex = !regex; invalidate(); }}>.*</button>{/if}
    {#if pending}
      <button type="button" onclick={cancel}>Cancel</button>
    {:else}
      <button type="submit" disabled={!ready || !term}>Find</button>
    {/if}
    <button type="button" aria-label="Previous match" title="Previous match (Shift+Enter)" disabled={Boolean(matchUnavailable())} onclick={() => move(-1)}>↑</button>
    <button type="button" aria-label="Next match" title="Next match (Enter)" disabled={Boolean(matchUnavailable())} onclick={() => move(1)}>↓</button>
    {#if matches?.continuation != null}
      <button type="button" onclick={() => void search(matches?.continuation ?? undefined)}>Find more</button>
    {/if}
    <button type="button" aria-label="Close Find" title="Close Find (Escape)" onclick={close}>×</button>
    <span role="status">
      {#if message}{message}
      {:else if pending}<span class="busy">Searching…</span>
      {:else if matches}
        {#if matches.matches.length}{index + 1} of {matches.matches.length.toLocaleString()}{:else}0 matches{/if}
        {#if matches.partial} · Partial{/if}{#if matches.raw} · Raw source{/if}
      {/if}
    </span>
  </form>
{/if}
