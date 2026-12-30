<script lang="ts">
  import ChevronRight from '@lucide/svelte/icons/chevron-right';
  import Circle from '@lucide/svelte/icons/circle';
  import CircleCheck from '@lucide/svelte/icons/circle-check';
  import LoaderCircle from '@lucide/svelte/icons/loader-circle';
  import { t } from '../../i18n.svelte';
  import { formatElapsed, formatTokens } from '../../chat/agents';
  import { clock, tickWhile } from '../../chat/clock.svelte';
  import { progressOpen, setProgressOpen } from '../../chat/progress-open';
  import { agentElapsed, runElapsed, segments, type RunProgress } from '../../chat/progress';

  let { progress, lineId, onreveal }: { progress: RunProgress; lineId: string; onreveal: (id: string) => void } = $props();
  let open = $state(progressOpen(lineId));
  function toggle() {
    open = !open;
    setProgressOpen(lineId, open);
  }
  const seg = $derived(segments(progress.steps));
  const step = $derived(progress.steps[progress.current]);
  const live = $derived(progress.running > 0);
  const mixed = $derived(new Set(progress.steps.map((s) => s.priority ?? 'medium')).size > 1);
  const who = $derived([progress.harness, progress.model].filter(Boolean).join(' · '));

  $effect(() => {
    if (live) return tickWhile();
  });
</script>

<section class="run" class:open aria-label={t('chat.progress.label')} data-tour="run-progress">
  <button class="head" aria-expanded={open} onclick={toggle}>
    <span class="dot" class:on={live || !!step}></span>
    <span class="what">
      {#if progress.steps.length}<b>{t(step ? 'chat.progress.step' : 'chat.progress.done', { done: step ? progress.current + 1 : progress.done, total: progress.steps.length })}</b>
        <span class="txt">{step?.text ?? ''}</span>{:else}<b>{t('chat.progress.working')}</b>{/if}
    </span>
    <span class="sum faint">
      {#if live}{t('chat.progress.running', { n: progress.running })} · {formatElapsed(runElapsed(progress, clock.now))}{/if}
      {#if progress.failed}<span class="bad">{t('chat.progress.failed', { n: progress.failed })}</span>{/if}
    </span>
    <span class="chev"><ChevronRight size={13} /></span>
  </button>
  {#if seg.length}
    <div class="bar" role="progressbar" aria-label={t('chat.progress.plan')} aria-valuetext={t('chat.progress.step', { done: progress.done, total: progress.steps.length })} aria-valuemin={0} aria-valuemax={progress.steps.length} aria-valuenow={progress.done}>
      {#each seg as s, i (i)}<span class="seg {s}"></span>{/each}
    </div>
  {/if}
  {#if progress.activity}<div class="act mono faint">{progress.activity}</div>{/if}
  {#if open}
    <div class="tree">
      {#if who}<div class="who faint">{who}</div>{/if}
      {#if progress.steps.length}
        {#if progress.agents.length}<div class="lbl">{t('chat.progress.plan')}</div>{/if}
        <ul class="plan" aria-label={t('chat.progress.plan')}>
          {#each progress.steps as s, i (i)}
            <li class={s.state}>
              {#if s.state === 'completed'}<CircleCheck size={12} />{:else if s.state === 'in_progress'}<LoaderCircle size={12} />{:else}<Circle size={12} />{/if}
              <span>{s.text}</span>
              {#if mixed && s.priority && s.priority !== 'medium'}<span class="prio {s.priority}">{t(`chat.progress.priority.${s.priority}`)}</span>{/if}
            </li>
          {/each}
        </ul>
      {/if}
      {#if progress.agents.length}
        {#if progress.steps.length}<div class="lbl">{t('chat.progress.agents')}</div>{/if}
        <ul class="subs">
          {#each progress.agents as a (a.id)}
            <li>
              <button class="sub {a.state}" aria-label={t('chat.progress.show', { name: `${a.name} ${a.description}, ${t(`chat.state.${a.state}`)}` })} onclick={() => onreveal(a.id)}>
                <span class="st {a.state}"></span>
                <b>{a.name}</b>{#if a.model && a.model !== progress.model}<span class="faint">{a.model}</span>{/if}
                <span class="d">{a.description}</span>
                <span class="m faint">{a.state === 'running' ? formatElapsed(agentElapsed(a, clock.now)) : t(`chat.state.${a.state}`)}{a.tokens ? ` · ↓ ${formatTokens(a.tokens)}` : ''}</span>
              </button>
              {#if a.activity}<div class="act mono faint">⎿ {a.activity}</div>{/if}
            </li>
          {/each}
        </ul>
      {/if}
    </div>
  {/if}
</section>

<style>
  .run {
    display: flex;
    flex-direction: column;
    gap: 4px;
    padding: 6px 12px 8px;
    border-top: 1px solid var(--border);
    font-size: var(--fs-sm);
    min-width: 0;
  }
  .head {
    display: flex;
    align-items: center;
    gap: 8px;
    min-height: 24px;
    padding: 0;
    border: 0;
    background: none;
    color: var(--text-2);
    font: inherit;
    text-align: left;
    cursor: pointer;
  }
  .dot {
    flex: none;
    width: 7px;
    height: 7px;
    border-radius: 50%;
    background: var(--st-held);
  }
  .dot.on {
    background: var(--st-working);
  }
  .what {
    display: flex;
    gap: 6px;
    min-width: 0;
    flex: 1;
    color: var(--text);
  }
  .what b {
    flex: none;
    white-space: nowrap;
  }
  .txt {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    color: var(--text-2);
  }
  .sum {
    flex: none;
    font-variant-numeric: tabular-nums;
  }
  .bad {
    color: var(--st-failed);
  }
  .chev {
    display: grid;
    color: var(--text-3);
    transition: transform var(--ease);
  }
  .open .chev {
    transform: rotate(90deg);
  }
  .bar {
    display: flex;
    gap: 3px;
  }
  .seg {
    flex: 1;
    height: 5px;
    border-radius: var(--radius-xs);
    background: var(--surface-2);
  }
  .seg.completed {
    background: var(--st-done);
  }
  .seg.in_progress {
    background: var(--st-working);
  }
  .act {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    font-size: var(--fs-sm);
  }
  .lbl {
    font-size: var(--fs-xs);
    font-weight: 600;
    letter-spacing: 0.04em;
    text-transform: uppercase;
    color: var(--text-3);
  }
  .tree {
    display: flex;
    flex-direction: column;
    gap: 6px;
    max-height: 40vh;
    overflow-y: auto;
    padding-top: 4px;
  }
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
  }
  .plan {
    margin-left: 3px;
    padding-left: 10px;
    border-left: 2px solid var(--border);
  }
  .plan li {
    display: flex;
    gap: 8px;
    padding: 2px 0;
    color: var(--text-2);
  }
  .plan li :global(svg) {
    flex: none;
    margin-top: 2px;
  }
  .plan .completed {
    color: var(--text-3);
  }
  .plan .completed > span:not(.prio) {
    text-decoration: line-through;
  }
  .plan .in_progress {
    color: var(--st-working);
  }
  .who {
    font-size: var(--fs-xs);
  }
  .prio {
    flex: none;
    margin-left: auto;
    font-size: var(--fs-xs);
    color: var(--text-3);
  }
  .prio.high {
    color: var(--attention-ink);
  }
  .subs {
    margin-left: 3px;
    padding-left: 10px;
    border-left: 2px solid var(--border);
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .sub {
    display: flex;
    align-items: center;
    gap: 8px;
    width: 100%;
    min-height: 26px;
    padding: 0;
    border: 0;
    background: none;
    color: var(--text);
    font: inherit;
    text-align: left;
    cursor: pointer;
  }
  .sub:hover {
    background: var(--surface-hover);
  }
  .st {
    flex: none;
    width: 6px;
    height: 6px;
    border-radius: 50%;
    background: var(--st-done);
  }
  .st.running {
    background: var(--st-working);
  }
  .st.failed {
    background: var(--st-failed);
  }
  .st.stopped {
    background: var(--st-held);
  }
  .d {
    min-width: 0;
    flex: 1;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    color: var(--text-2);
  }
  .m {
    flex: none;
    font-variant-numeric: tabular-nums;
  }
  .subs .act {
    padding-left: 13px;
  }
  .head:focus-visible,
  .sub:focus-visible {
    outline: 2px solid var(--focus);
    outline-offset: 1px;
  }
  .head:hover .chev {
    color: var(--text);
  }
  :global(:root.phone) .head,
  :global(:root.phone) .sub {
    min-height: var(--touch);
  }
</style>
