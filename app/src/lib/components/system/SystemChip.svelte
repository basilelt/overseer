<script lang="ts">
  import Activity from '@lucide/svelte/icons/activity';
  import { app } from '../../state.svelte';
  import { settings } from '../../settings/settings.svelte';
  import { t } from '../../i18n.svelte';
  import { system } from '../../system/monitor.svelte';
  import { allSystemHidden, chipLevel, chipText, wantsGpu } from '../../system/format';
  import { systemSession } from '../../system/session';
  import { st } from '../../system/strings';

  const session = $derived(systemSession(app.connected, app.conn, !!app.client));
  const text = $derived(system.unavailable ? null : chipText(system.current, settings.systemHidden));
  const short = $derived(system.unavailable ? null : chipText(system.current, settings.systemHidden, true));
  const tone = $derived(chipLevel(system.current, settings.systemHidden));
  const host = $derived(app.conn.target.kind === 'local' ? t('host.local') : app.conn.target.label);

  const allHidden = $derived(allSystemHidden(settings.systemHidden));

  $effect(() => {
    if (!session || !app.client || allHidden) return;
    return system.use(session, app.client, 'chip', () => wantsGpu(settings.systemHidden));
  });
</script>

{#if text}
  <button class="chip {tone}" data-tour="chips" title={`${st('chip', { host })}: ${text}`} aria-label={st('chip', { host })} onclick={() => app.open('system')}>
    <Activity size={13} />
    <span class="mono full">{text}</span>
    <span class="mono short">{short}</span>
  </button>
{/if}

<style>
  .chip {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    height: 26px;
    padding: 0 8px;
    border: 1px solid var(--border);
    border-radius: var(--radius-xl);
    color: var(--text-2);
    font-size: var(--fs-sm);
    white-space: nowrap;
    flex: none;
    transition: background var(--ease);
  }
  .short {
    display: none;
  }
  @container titlebar (max-width: 1320px) {
    .full {
      display: none;
    }
    .short {
      display: inline;
    }
  }
  @container titlebar (max-width: 1200px) {
    .short {
      display: none;
    }
  }
  .chip:hover {
    background: var(--surface-hover);
    color: var(--text);
  }
  .chip.warn {
    color: var(--warn);
    border-color: color-mix(in srgb, var(--warn) 45%, var(--border));
  }
  .chip.crit {
    color: var(--st-failed);
    border-color: color-mix(in srgb, var(--st-failed) 45%, var(--border));
  }
</style>
