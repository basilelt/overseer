<script lang="ts">
  import type { Level } from '../../severity';

  let { used, pace = null, tone = 'ok' }: { used: number; pace?: number | null; tone?: Level } = $props();
</script>

<span class="bar">
  <span class="fill {tone}" style:width="{Math.min(100, Math.max(0, used))}%"></span>
  {#if pace != null}<span class="pace" style:left="{pace}%"></span>{/if}
</span>

<style>
  .bar {
    position: relative;
    display: block;
    height: 6px;
    background: var(--surface-2);
    border-radius: var(--radius-sm);
    overflow: hidden;
  }
  .fill {
    display: block;
    height: 100%;
    background: var(--text-3);
  }
  .fill.warn {
    background: var(--warn);
  }
  .fill.crit {
    background: var(--st-failed);
  }
  .pace {
    position: absolute;
    top: 0;
    bottom: 0;
    width: 2px;
    margin-left: -1px;
    background: var(--text);
    opacity: 0.7;
  }
</style>
