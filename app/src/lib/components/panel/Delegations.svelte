<script lang="ts">
  import { agentName } from '../../agents';
  import { t } from '../../i18n.svelte';
  import type { Delegation } from '../../panel/delegations';
  import { app } from '../../state.svelte';
  import { formatCost } from '../../usage/format';
  import AgentGlyph from '../ui/AgentGlyph.svelte';

  let { items }: { items: Delegation[] } = $props();
</script>

<ul class="deleg" data-tour="delegations">
  {#each items as d (d.task.id)}
    <li style:padding-left="{(d.depth - 1) * 12}px">
      <button class="row" onclick={() => app.open('taskDetail', d.task.id)} title={d.task.title}>
        <AgentGlyph agent={d.task.agent} size={12} />
        <span class="name" title={agentName(app.agents, d.task.agent)}>#{d.task.number} {d.task.title}</span>
        <span class="state faint {d.task.status}">{t(`kanban.col.${d.task.status}`)}</span>
        {#if d.task.cost?.cost != null}<span class="usd faint mono">{formatCost(d.task.cost.cost, d.task.cost.partial)}</span>{/if}
      </button>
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
    background: var(--hover);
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
  }
  .in_progress {
    color: var(--st-working);
  }
</style>
