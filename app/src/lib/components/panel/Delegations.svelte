<script lang="ts">
  import { acpTitles, titleOf } from '../../acp/acp.svelte';
  import { openAcpTab } from '../../acp/open';
  import { agentName } from '../../agents';
  import '../../i18n/parts/delegation.use';
  import { t } from '../../i18n.svelte';
  import { acpDelegationState, type Delegation } from '../../panel/delegations';
  import { app } from '../../state.svelte';
  import { formatCost } from '../../usage/format';
  import AgentGlyph from '../ui/AgentGlyph.svelte';

  let { items }: { items: Delegation[] } = $props();

  function openAcp(s: NonNullable<Delegation['acp']>) {
    acpTitles.set(s.id, titleOf(s));
    openAcpTab(s.id);
  }
</script>

<ul class="deleg" data-tour="delegations">
  {#each items as d (d.task ? d.task.id : d.acp.id)}
    <li style:padding-left="{(d.depth - 1) * 12}px">
      {#if d.task}
        <button class="row" onclick={() => app.open('taskDetail', d.task.id)} title={d.task.title}>
          <AgentGlyph agent={d.task.agent} size={12} />
          <span class="name" title={agentName(app.agents, d.task.agent)}>#{d.task.number} {d.task.title}</span>
          <span class="state faint {d.task.status}">{t(`kanban.col.${d.task.status}`)}</span>
          <span class="usd faint mono">{d.task.cost?.cost != null ? formatCost(d.task.cost.cost, d.task.cost.partial) : ''}</span>
        </button>
      {:else}
        {@const st = acpDelegationState(d.acp)}
        <button class="row" onclick={() => openAcp(d.acp)} title={titleOf(d.acp)}>
          <AgentGlyph agent={d.acp.agent} size={12} />
          <span class="name" title={d.acp.name ?? d.acp.agent}>{titleOf(d.acp)}</span>
          <span class="state faint {st}">{t(`delegation.acp.${st}`)}</span>
          <span class="usd"></span>
        </button>
      {/if}
    </li>
  {/each}
</ul>

<style>
  .deleg {
    list-style: none;
    margin: 0;
    padding: 0 8px;
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .row {
    display: flex;
    align-items: center;
    gap: 6px;
    width: 100%;
    min-width: 0;
    min-height: 26px;
    padding: 2px 6px;
    border-radius: var(--radius);
    font-size: var(--fs-sm);
    text-align: left;
  }
  :global(:root.phone) .row {
    min-height: var(--touch);
    font-size: var(--fs-md);
  }
  .row:hover {
    background: var(--surface-hover);
  }
  .name {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .state,
  .usd {
    flex: none;
    font-size: var(--fs-sm);
    text-align: right;
  }
  .state {
    min-width: 72px;
  }
  .usd {
    min-width: 48px;
  }
  .in_progress,
  .running {
    color: var(--st-working);
  }
  .input {
    color: var(--st-input-ink);
  }
  .failed {
    color: var(--attention-ink);
  }
</style>
