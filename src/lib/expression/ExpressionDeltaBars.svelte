<script lang="ts">
  import { ChevronDown, Equal, Lock, Unlock } from 'lucide-svelte';
  import { tooltip } from '../tooltip';
  import { bilateralDeltas } from './asymmetry';
  import type { ExpressionOptions, ExpressionSource } from './types';

  let {
    source,
    options,
    previewActions,
    mirrorLock = $bindable(false),
    busy = false,
    onEqualize,
  }: {
    source: ExpressionSource;
    options: ExpressionOptions;
    previewActions?: Record<string, number>;
    mirrorLock?: boolean;
    busy?: boolean;
    onEqualize: () => void;
  } = $props();

  const deltas = $derived(bilateralDeltas(source, options, previewActions));
  const asymmetricCount = $derived(deltas.filter(d => d.asymmetric).length);
</script>

<details class="editor-advanced expression-asymmetry">
  <summary use:tooltip={'Inspect Left vs Right activation balance and lock symmetric eyelid edits.'}>
    <span>L/R asymmetry <small>{asymmetricCount ? `${asymmetricCount} Δ` : 'Balanced'}</small></span>
    <ChevronDown size={13}/>
  </summary>
  <div class="editor-advanced-body">
    <div class="mirror-toolbar">
      <button
        class="compact-button"
        class:active={mirrorLock}
        aria-pressed={mirrorLock}
        disabled={busy}
        onclick={() => mirrorLock = !mirrorLock}
        use:tooltip={'When locked, adjusting Left or Right eyelid sliders mirrors the same value to the opposite eye.'}
      >
        {#if mirrorLock}<Lock size={12}/> Mirror locked{:else}<Unlock size={12}/> Mirror lock{/if}
      </button>
      <button
        class="compact-button"
        disabled={busy}
        onclick={onEqualize}
        use:tooltip={'Average Left and Right eyelid activations into a balanced pair.'}
      ><Equal size={12}/> Equalize eyes</button>
    </div>
    <div class="delta-list" aria-label="Left and right expression activation bars">
      {#each deltas as row (row.id)}
        <div class="delta-row" class:asymmetric={row.asymmetric}>
          <div class="delta-meta">
            <span>{row.label}</span>
            <small>{row.delta === 0 ? '0%' : (row.delta > 0 ? 'L +' : 'R +') + Math.round(Math.abs(row.delta) * 100) + '%'}</small>
          </div>
          <div class="delta-bars" aria-hidden="true">
            <div class="bar-half left"><span style:width={Math.round(row.left * 100) + '%'}></span></div>
            <div class="bar-divider"></div>
            <div class="bar-half right"><span style:width={Math.round(row.right * 100) + '%'}></span></div>
          </div>
        </div>
      {/each}
    </div>
  </div>
</details>

<style>
  .expression-asymmetry summary span { display: inline-flex; align-items: center; gap: 6px; }
  .expression-asymmetry summary small { font-size: 9px; color: var(--muted); }
  .mirror-toolbar { display: grid; grid-template-columns: 1fr 1fr; gap: 6px; margin-bottom: 10px; }
  .mirror-toolbar button { justify-content: center; font-size: 10px; }
  .delta-list { display: grid; gap: 7px; }
  .delta-row { display: grid; gap: 3px; }
  .delta-meta { display: flex; justify-content: space-between; font-size: 9px; color: var(--muted); }
  .delta-row.asymmetric .delta-meta small { color: var(--accent); font-weight: 600; }
  .delta-bars { display: grid; grid-template-columns: 1fr 1px 1fr; align-items: center; height: 6px; border-radius: 3px; background: var(--deep); overflow: hidden; }
  .bar-half { height: 100%; display: flex; }
  .bar-half.left { justify-content: flex-end; }
  .bar-half.right { justify-content: flex-start; }
  .bar-half span { display: block; height: 100%; background: var(--accent); opacity: 0.85; }
  .bar-divider { width: 1px; height: 100%; background: var(--line); }
</style>
