<script lang="ts">
  import '../i18n/parts/acp.use';
  import Check from '@lucide/svelte/icons/check';
  import Circle from '@lucide/svelte/icons/circle';
  import CircleDot from '@lucide/svelte/icons/circle-dot';
  import ChevronRight from '@lucide/svelte/icons/chevron-right';
  import { t } from '../i18n.svelte';
  import type { AcpPlanEntry } from './types';

  let { entries }: { entries: AcpPlanEntry[] } = $props();
  let open = $state(true);
  const done = $derived(entries.filter((e) => e.status === 'completed').length);
</script>

<div class="plan">
  <button class="head" aria-expanded={open} onclick={() => (open = !open)}>
    <span class="chev" class:open><ChevronRight size={13} /></span>
    <span class="ttl">{t('acp.plan')}</span>
    <span class="faint">{t('acp.plan.progress', { done, n: entries.length })}</span>
  </button>
  {#if open}
    <ul>
      {#each entries as e, i (i)}
        <li class={e.status}>
          <span class="ti">{#if e.status === 'completed'}<Check size={13} />{:else if e.status === 'in_progress'}<CircleDot size={13} />{:else}<Circle size={13} />{/if}</span>
          <span>{e.content}</span>
        </li>
      {/each}
    </ul>
  {/if}
</div>

<style>
  .plan {
    border-top: 1px solid var(--border);
    background: var(--bg);
    font-size: var(--fs-sm);
  }
  .head {
    display: flex;
    align-items: center;
    gap: 6px;
    width: 100%;
    min-height: 30px;
    padding: 0 12px;
    border: 0;
    background: none;
    color: var(--text-2);
    font: inherit;
    cursor: pointer;
  }
  .ttl {
    font-weight: 600;
    color: var(--text);
  }
  .chev {
    display: grid;
    transition: transform var(--ease);
  }
  .chev.open {
    transform: rotate(90deg);
  }
  ul {
    margin: 0;
    padding: 0 12px 8px;
    max-height: 30vh;
    overflow-y: auto;
    list-style: none;
    display: flex;
    flex-direction: column;
    gap: 3px;
  }
  li {
    display: flex;
    align-items: flex-start;
    gap: 7px;
    color: var(--text);
  }
  .ti {
    display: grid;
    padding-top: 2px;
    color: var(--text-3);
  }
  li.completed {
    color: var(--text-3);
    text-decoration: line-through;
  }
  li.completed .ti {
    color: var(--st-input);
  }
  li.in_progress .ti {
    color: var(--st-working);
  }
</style>
