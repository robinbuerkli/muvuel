<script lang="ts">
  import { tick } from 'svelte';
  import type { PayloadFormat } from './payload';
  import type { Breadcrumb } from './tree';

  let { items, format, navigate }: {
    items: readonly Breadcrumb[];
    format: PayloadFormat;
    navigate: (item: Breadcrumb, child: Breadcrumb) => void;
  } = $props();
  let trail = $state<HTMLElement>();
  const ambiguous = $derived(items.some(item => item.duplicate));

  $effect(() => {
    if (!items.length || !trail) return;
    const element = trail;
    void tick().then(() => { if (trail === element) element.scrollLeft = element.scrollWidth; });
  });
</script>

{#if items.length}
  <div class="breadcrumb-bar">
    <nav aria-label="Structure path" bind:this={trail}>
      <ol>
        {#each items as item, index (item.id)}
          {@const label = index === 0 ? (format === 'xml' ? 'Document' : 'Root') : item.label || '""'}
          <li>
            {#if index > 0}<span class="crumb-divider" aria-hidden="true">/</span>{/if}
            {#if index + 1 < items.length}
              <button type="button" title={label} aria-label={'Go to ' + label} onclick={() => navigate(item, items[index + 1])}>{label}</button>
            {:else}
              <span class="crumb-current" aria-current="location" title={label}>{label}</span>
            {/if}
          </li>
        {/each}
      </ol>
    </nav>
    {#if ambiguous}<span class="duplicate" title="Duplicate keys make this pointer ambiguous">Ambiguous path</span>{/if}
  </div>
{/if}

<style>
  .breadcrumb-bar { display: flex; flex: none; min-width: 0; align-items: center; gap: 8px; padding: 2px 12px; }
  nav { min-width: 0; overflow: auto hidden; scrollbar-width: thin; }
  ol { display: flex; align-items: center; gap: 4px; list-style: none; width: max-content; padding: 0; margin: 0; font: 11px var(--mono); }
  li { display: flex; align-items: center; gap: 4px; }
  button, .crumb-current { max-width: 20ch; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  button { min-height: 24px; border-color: transparent; padding: 2px 4px; font: inherit; }
  button:focus-visible { outline-offset: -2px; }
  .crumb-divider { color: var(--muted); }
  .crumb-current { color: var(--accent); padding: 2px 4px; }
  .duplicate { flex: none; }
</style>
