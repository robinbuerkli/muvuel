<script lang="ts">
  import { onMount } from 'svelte';
  import { visibleRows, type Node } from './tree';

  let { nodes, expanded, selected, choose, toggle, showJson, resume, remember }: {
    nodes: readonly Node[];
    expanded: readonly number[];
    selected: number | null;
    choose: (index: number) => void;
    toggle: (index: number) => void;
    showJson: (index: number) => void;
    resume: () => number | undefined;
    remember: (scroll: number) => void;
  } = $props();

  const rowHeight = 32;
  let viewport: HTMLDivElement;
  let y = $state(0);
  let height = $state(0);
  const rows = $derived(visibleRows(nodes, expanded));
  const first = $derived(Math.max(0, Math.floor(y / rowHeight) - 5));
  const shown = $derived(rows.slice(first, Math.ceil((y + height) / rowHeight) + 5));
  const active = $derived(selected ?? rows[0]);

  onMount(() => {
    const index = selected === null ? -1 : rows.indexOf(selected);
    viewport.scrollTop = resume() ?? (index < 0 ? 0 : Math.max(0, (index + 1) * rowHeight - viewport.clientHeight));
  });

  function move(position: number, select = true) {
    const index = rows[position];
    if (index === undefined) return;
    if (select) choose(index);
    const top = position * rowHeight;
    if (top < y) viewport.scrollTop = top;
    if (top + rowHeight > y + height) viewport.scrollTop = top + rowHeight - height;
  }

  export function reveal(index: number) { move(rows.indexOf(index), false); }
  export function select(index: number) { move(rows.indexOf(index)); }

  function navigate(event: KeyboardEvent) {
    if (active === undefined) return;
    const position = rows.indexOf(active);
    const node = nodes[active];
    switch (event.key) {
      case 'ArrowDown': move(position + 1); break;
      case 'ArrowUp': move(position - 1); break;
      case 'Home': move(0); break;
      case 'End': move(rows.length - 1); break;
      case 'ArrowRight':
        if (node.children && !expanded.includes(active)) toggle(active);
        else if (node.children) move(position + 1);
        break;
      case 'ArrowLeft':
        if (node.children && expanded.includes(active)) toggle(active);
        else if (node.parent !== null) move(rows.indexOf(node.parent));
        break;
      case 'Enter':
        if (node.children) toggle(active);
        else showJson(active);
        break;
      case ' ': showJson(active); break;
      default: return;
    }
    event.preventDefault();
  }
</script>

<span id="tree-reveal-help" hidden>Press Space to show the selected row in Source.</span>
<div class="tree-scroll" role="tree" aria-label="Document structure" aria-describedby="tree-reveal-help" aria-keyshortcuts="Space" tabindex="0"
  aria-activedescendant={active !== undefined && shown.includes(active) ? `node-${active}` : undefined}
  bind:this={viewport} bind:clientHeight={height} onscroll={() => { y = viewport.scrollTop; remember(y); }} onkeydown={navigate}>
  <div style:height={`${rows.length * rowHeight}px`} class="tree-space">
    <div style:transform={`translateY(${first * rowHeight}px)`}>
      {#each shown as index (index)}
        {@const node = nodes[index]}
        <div role="treeitem" id={`node-${index}`} aria-level={node.depth + 1} aria-selected={active === index}
          aria-expanded={node.children ? expanded.includes(index) : undefined}
          class="tree-row" class:chosen={active === index} tabindex="-1" title={`Show ${node.label || 'empty key'} in Source (Space)`}
          style:padding-left={`${12 + Math.min(node.depth, 24) * 17}px`}
          onclick={() => { viewport.focus(); showJson(index); }} onkeydown={undefined}>
          {#if node.children}
            <button class="branch" type="button" aria-label={`${expanded.includes(index) ? 'Collapse' : 'Expand'} ${node.label}`}
              title={expanded.includes(index) ? 'Collapse' : 'Expand'}
              tabindex="-1" onclick={(event) => { event.stopPropagation(); viewport.focus(); choose(index); toggle(index); }}>
              {expanded.includes(index) ? '⌄' : '›'}
            </button>
          {:else}
            <span class="leaf" aria-hidden="true">·</span>
          {/if}
          <span class="node-label">{node.label || '""'}</span>
          <span class={`node-value ${node.kind}`}>{node.preview}</span>
          {#if node.duplicate}<span class="duplicate" title="Duplicate key">duplicate</span>{/if}
        </div>
      {/each}
    </div>
  </div>
</div>
