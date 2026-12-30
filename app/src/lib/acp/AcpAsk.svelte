<script lang="ts">
  import '../i18n/parts/acp.use';
  import Hand from '@lucide/svelte/icons/hand';
  import { t } from '../i18n.svelte';
  import type { Block } from './reduce';

  type Ask = Extract<Block, { kind: 'permission' }>;

  let { ask, title, busy = false, onanswer }: { ask: Ask; title: string; busy?: boolean; onanswer: (optionId: string | null) => void } = $props();

  const summary = $derived.by(() => {
    const o = ask.outcome;
    if (!o) return null;
    if (o.outcome !== 'selected') return t('acp.perm.cancelled');
    const opt = ask.options.find((x) => x.optionId === o.optionId);
    const name = opt?.name ?? o.optionId;
    return t(opt?.kind.startsWith('reject') ? 'acp.perm.denied' : 'acp.perm.allowed', { name });
  });
  const primary = $derived(ask.options.find((o) => o.kind === 'allow_once') ?? ask.options.find((o) => o.kind.startsWith('allow')));
</script>

{#if summary}
  <div class="done faint">{summary}{title ? ` · ${title}` : ''}</div>
{:else}
  <div class="ask" role="group" aria-label={t('acp.perm.title')} data-ask={ask.reqId}>
    <div class="head"><Hand size={15} /><span class="ttl">{t('acp.perm.title')}</span></div>
    {#if title}<div class="what">{title}</div>{/if}
    <div class="opts">
      {#each ask.options as o (o.optionId)}
        <button class="btn" class:primary={o === primary} disabled={busy} data-option={o.optionId} onclick={() => onanswer(o.optionId)}>{o.name}</button>
      {/each}
      <button class="btn" disabled={busy} data-cancel onclick={() => onanswer(null)}>{t('acp.perm.cancel')}</button>
    </div>
  </div>
{/if}

<style>
  .ask {
    display: flex;
    flex-direction: column;
    gap: 8px;
    padding: 10px 12px;
    border: 1px solid var(--state-attention);
    border-radius: var(--radius-lg);
    background: var(--surface);
  }
  .head {
    display: flex;
    align-items: center;
    gap: 6px;
    color: var(--attention-ink);
    font-size: var(--fs-sm);
    font-weight: 600;
  }
  .what {
    font-size: var(--fs-md);
    overflow-wrap: anywhere;
    color: var(--text);
  }
  .opts {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
  }
  .done {
    font-size: var(--fs-sm);
    text-align: center;
  }
  :global(.phone) .opts .btn {
    min-height: 44px;
    flex: 1 1 40%;
    justify-content: center;
  }
</style>
