<script lang="ts">
  import { untrack } from 'svelte';
  import Square from '@lucide/svelte/icons/square';
  import X from '@lucide/svelte/icons/x';
  import { app } from '../../state.svelte';
  import { ui } from '../../mobile/ui.svelte';
  import { clock, LOG } from '../../record/record';
  import { recorder, rt } from '../../record/record.svelte';
  import { phoneOrMobile } from '../../mobile/phone.svelte';

  $effect(() => {
    const v = phoneOrMobile() ? ui.tab : app.view;
    untrack(() => recorder.note('view', LOG.view(v)));
  });

  $effect(() => {
    const o = app.overlay;
    if (o) untrack(() => recorder.note('view', LOG.overlay(o)));
  });
</script>

<div class="pill" class:phone={phoneOrMobile()} data-rec-skip data-rec-pill role="status">
  <span class="dot" aria-hidden="true"></span>
  <span class="mono">{rt('recording', { time: clock(recorder.elapsed) })}</span>
  <span class="faint">· {rt('actions', { n: recorder.count })}</span>
  <button class="btn primary stop" onclick={() => void recorder.stop()}><Square size={11} fill="currentColor" />{rt('stop')}</button>
  <button class="icon-btn" aria-label={rt('discard')} title={rt('discard')} onclick={() => recorder.cancel()}><X size={14} /></button>
</div>

<style>
  .pill {
    position: fixed;
    left: 50%;
    bottom: calc(16px + var(--safe-bottom, env(safe-area-inset-bottom, 0px)));
    transform: translateX(-50%);
    z-index: var(--z-record);
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 4px 4px 4px 12px;
    max-width: calc(100vw - 32px);
    border: 1px solid var(--border);
    border-radius: var(--radius-pill);
    background: var(--surface);
    box-shadow: var(--shadow-pop);
    font-size: var(--fs-sm);
    white-space: nowrap;
  }
  .pill.phone {
    bottom: calc(72px + var(--safe-bottom, env(safe-area-inset-bottom, 0px)));
  }
  .dot {
    width: 8px;
    height: 8px;
    border-radius: 50%;
    background: var(--st-failed);
  }
  .mono {
    font-family: var(--mono);
  }
  .stop {
    border-radius: var(--radius-pill);
    padding: 2px 10px;
  }
</style>
