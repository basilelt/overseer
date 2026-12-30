<script lang="ts">
  import { onMount } from 'svelte';
  import Modal from '../ui/Modal.svelte';
  import AgentIcon from '../sidebar/AgentIcon.svelte';
  import { app } from '../../state.svelte';
  import { t } from '../../i18n.svelte';
  import type { HoldPlan } from '../../daemon/api';
  import { isOff } from '../../session/grouping';
  import { blockers, stalled } from '../../session/close-force';
  import { lineGone } from '../../session/gone';
  import { targetItems, targetName } from '../../workspace/wsactions';
  import { errorText } from '../../error-text';
  import { lineKey } from '../../session/keys';

  let { onclose }: { onclose: () => void } = $props();

  const arg = app.overlayArg;
  const mode: 'hold' | 'resume' | 'close' = arg === 'resume' || arg === 'close' ? arg : 'hold';
  const checked = mode !== 'resume';
  const target = app.broadcastTarget ?? { kind: 'items' as const, keys: [] };
  const name = targetName(target);
  let lines = $state.raw(targetItems(target).filter((i) => i.lineId && (mode === 'close' || (mode === 'hold' ? !isOff(i) : isOff(i)))));

  let plans = $state<Record<string, HoldPlan | 'loading'>>({});
  let chosen = $state(new Set<string>());
  let busy = $state(false);
  let done = $state<Record<string, string>>({});

  const okOf = (p: HoldPlan | 'loading' | undefined) => !!p && p !== 'loading' && !p.error && Object.values(p.predicates ?? {}).every((c) => c.ok);

  onMount(async () => {
    if (mode === 'resume') {
      chosen = new Set(lines.map((l) => l.lineId!));
      return;
    }
    plans = Object.fromEntries(lines.map((l) => [l.lineId!, 'loading' as const]));
    await Promise.all(
      lines.map(async (l) => {
        const p = await (mode === 'close' ? app.api.closePlan : app.api.holdPlan)(l.lineId!).catch((e) => (lineGone(e) ? null : ({ error: errorText(e) } as HoldPlan)));
        if (!p) return forget(l.lineId!);
        plans = { ...plans, [l.lineId!]: p };
        if (okOf(p)) chosen = new Set([...chosen, l.lineId!]);
      }),
    );
  });

  function forget(id: string) {
    app.dropLine(id);
    lines = lines.filter((l) => l.lineId !== id);
    chosen = new Set([...chosen].filter((x) => x !== id));
    if (!lines.length) onclose();
  }

  function toggle(id: string) {
    const next = new Set(chosen);
    if (next.has(id)) next.delete(id);
    else next.add(id);
    chosen = next;
  }

  async function apply() {
    busy = true;
    for (const id of chosen) {
      try {
        if (mode === 'hold') await app.api.hold(id);
        else if (mode === 'close') await app.api.close(id, false, !!stalled(plans[id]));
        else await app.resumeLine({ key: lineKey(id), lineId: id, kind: '', group: 'stopped', state: 'closed', title: '', at: '' });
        done = { ...done, [id]: 'ok' };
      } catch (e) {
        if (lineGone(e)) forget(id);
        else done = { ...done, [id]: errorText(e) };
      }
    }
    busy = false;
    await app.refresh().catch(() => {});
  }

  const finished = $derived(Object.keys(done).length > 0 && !busy);
</script>

<Modal title={t(mode === 'hold' ? 'hold.titleHold' : mode === 'close' ? 'hold.titleClose' : 'hold.titleResume', { name })} {onclose} width={520}>
  <p class="intro muted">{t(mode === 'hold' ? 'hold.introHold' : mode === 'close' ? 'hold.introClose' : 'hold.introResume')}</p>
  <ul class="rows">
    {#each lines as l (l.key)}
      {@const id = l.lineId!}
      {@const p = plans[id]}
      {@const ok = mode === 'resume' || okOf(p)}
      {@const waiting = mode === 'close' ? stalled(p) : null}
      <li>
        <label class:off={!ok && !waiting}>
          <input type="checkbox" disabled={(!ok && !waiting) || finished} checked={chosen.has(id)} onchange={() => toggle(id)} />
          <AgentIcon kind={l.kind} size={12} />
          <span class="title">{l.title}</span>
          {#if done[id]}
            <span class="st" class:bad={done[id] !== 'ok'} title={done[id] === 'ok' ? undefined : done[id]}>{done[id] === 'ok' ? t(mode === 'hold' ? 'hold.held' : mode === 'close' ? 'hold.closed' : 'hold.resumed') : done[id]}</span>
          {:else if p === 'loading'}
            <span class="st">{t('common.loading')}</span>
          {:else if waiting}
            {@const msg = t(waiting === 'waiting' ? 'hold.waiting' : waiting === 'turn' ? 'hold.turn' : 'hold.unknown')}
            <span class="st bad" title={msg}>{msg}</span>
          {:else if checked}
            <span class="st" class:good={ok} class:bad={!ok}>{ok ? t(mode === 'close' ? 'hold.safeClose' : 'hold.safe') : blockers(p).join(' · ')}</span>
          {/if}
        </label>
      </li>
    {:else}
      <li class="faint none">{t('hold.none')}</li>
    {/each}
  </ul>
  {#snippet footer()}
    {#if finished}
      <button class="btn primary" onclick={onclose}>{t('broadcast.done')}</button>
    {:else}
      <button class="btn ghost" onclick={onclose}>{t('common.cancel')}</button>
      <button class="btn primary" disabled={!chosen.size || busy} onclick={apply}>{t(mode === 'hold' ? 'hold.confirmHold' : mode === 'close' ? 'hold.confirmClose' : 'hold.confirmResume', { n: chosen.size })}</button>
    {/if}
  {/snippet}
</Modal>

<style>
  .intro {
    margin: 0 0 10px;
    font-size: var(--fs-md);
  }
  .rows {
    list-style: none;
    margin: 0;
    padding: 4px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    max-height: 300px;
    overflow: auto;
  }
  label {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 4px 6px;
    border-radius: var(--radius-sm);
  }
  .off {
    color: var(--text-3);
  }
  .title {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .st {
    font-size: var(--fs-xs);
    color: var(--text-3);
    max-width: 55%;
    text-align: right;
  }
  .good {
    color: var(--st-input);
  }
  .bad {
    color: var(--st-failed);
  }
  .none {
    padding: 8px;
    font-size: var(--fs-sm);
  }
</style>
