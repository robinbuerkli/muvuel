<script lang="ts">
  import type { Snippet } from 'svelte';

  let { split, share = $bindable(), commit, children }: {
    split: boolean;
    share: number;
    commit: () => void;
    children: Snippet<[Snippet]>;
  } = $props();

  const dividerSize = 8;
  let windowWidth = $state(0);
  let width = $state(0);
  let height = $state(0);
  let drag: { id: number; coordinate: number; size: number } | undefined;
  const stacked = $derived(windowWidth > 0 && windowWidth <= 500);
  const available = $derived(Math.max(0, (stacked ? height : width) - dividerSize));
  const minimum = $derived(Math.min(stacked ? 132 : 180, Math.floor(available / 2)));
  const maximum = $derived(available - minimum);
  const size = $derived(Math.max(minimum, Math.min(maximum, Math.round(available * share))));
  const fraction = $derived(available ? size / available : share);

  function resize(next: number) {
    if (available) share = Math.max(minimum, Math.min(maximum, next)) / available;
  }

  function coordinate(event: PointerEvent) { return stacked ? event.clientY : event.clientX; }

  function start(event: PointerEvent & { currentTarget: HTMLDivElement }) {
    if (drag || event.button !== 0) return;
    event.currentTarget.focus({ preventScroll: true });
    event.currentTarget.setPointerCapture(event.pointerId);
    drag = { id: event.pointerId, coordinate: coordinate(event), size };
  }

  function move(event: PointerEvent) {
    if (drag?.id === event.pointerId) resize(drag.size + coordinate(event) - drag.coordinate);
  }

  function finish(event: PointerEvent) {
    if (drag?.id !== event.pointerId) return;
    drag = undefined;
    commit();
  }

  function keydown(event: KeyboardEvent) {
    if (event.key === (stacked ? 'ArrowUp' : 'ArrowLeft')) resize(size - 24);
    else if (event.key === (stacked ? 'ArrowDown' : 'ArrowRight')) resize(size + 24);
    else if (event.key === 'Home') resize(minimum);
    else if (event.key === 'End') resize(maximum);
    else return;
    event.preventDefault();
    commit();
  }
</script>

<svelte:window bind:innerWidth={windowWidth} />

{#snippet divider()}
  {#if split}
    <!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions (A focusable splitter adjusts pane size.) -->
    <div class="pane-divider" role="separator" tabindex="0" aria-label="Resize Source and Structure"
      aria-orientation={stacked ? 'horizontal' : 'vertical'} aria-controls="workbench-source"
      aria-valuemin={minimum} aria-valuemax={maximum} aria-valuenow={size}
      aria-valuetext={`${Math.round(fraction * 100)}% Source`} title="Drag or use the arrow keys to resize"
      onpointerdown={start} onpointermove={move} onpointerup={finish} onpointercancel={finish}
      onlostpointercapture={finish} onkeydown={keydown}></div>
  {/if}
{/snippet}

<main class="workbench" class:split class:stacked bind:clientWidth={width} bind:clientHeight={height}
  style:--source-share={fraction + 'fr'} style:--structure-share={(1 - fraction) + 'fr'} style:--divider-size={dividerSize + 'px'}>
  {@render children(divider)}
</main>
