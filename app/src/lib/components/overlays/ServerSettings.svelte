<script lang="ts">
  import { hostId } from '../../hooks';
  import '../../i18n/parts/settings.use';
  import { untrack } from 'svelte';
  import TriangleAlert from '@lucide/svelte/icons/triangle-alert';
  import { t } from '../../i18n.svelte';
  import { lid, lidAvailable, loadLid, setLid } from '../../lifecycle/lid.svelte';
  import { lingerOff } from '../../lifecycle/lifecycle';
  import { lifecycle, loadLifecycle, patchLifecycle } from '../../lifecycle/lifecycle.svelte';
  import { toggleAutostart } from '../../lifecycle/lifecycle-switch';
  import { app } from '../../state.svelte';
  import type { AfterReboot } from '../../types';

  let { row = () => true, hit = () => false }: { row?: (id: string) => boolean; hit?: (id: string) => boolean } = $props();

  const modes: AfterReboot[] = ['agents', 'shells', 'nothing'];
  const s = $derived(lifecycle.status);
  const auto = $derived(s?.autostart);
  const target = $derived(app.conn.target);
  const remote = $derived(target.kind !== 'local');

  const openHost = $derived(app.connected && app.conn.phase === 'connected' ? hostId(app.conn) : null);
  $effect(() => {
    void openHost;
    untrack(() => loadLifecycle(true));
    untrack(() => loadLid(true));
  });
</script>

<section>
  <h3>{t('settings.server')}</h3>
  {#if s && auto}
    {#if row('keepRunning')}
      {#if auto.supported}
        <label class="row" class:hit={hit('keepRunning')}>
          <span
            >{t('settings.keepRunning')}<small
              >{t('settings.keepRunningHint', { platform: auto.platform })}{auto.platform === 'launchd' ? ` ${t('settings.keepRunningMac')}` : ''}</small
            ></span
          >
          <input type="checkbox" class="switch" checked={auto.enabled} disabled={lifecycle.busy} onchange={(e) => toggleAutostart(e.currentTarget)} />
        </label>
        {#if lingerOff(s)}
          <div class="row warn">
            <span class="msg"><TriangleAlert size={13} />{t('settings.lingerOff', { command: auto.lingerCommand ?? '' })}</span>
            <button class="btn" disabled={lifecycle.busy} onclick={() => patchLifecycle({ linger: true })}>{t('settings.lingerEnable')}</button>
          </div>
        {/if}
      {:else}
        <p class="faint">{t('settings.keepRunningUnsupported')}</p>
      {/if}
    {/if}
    {#if row('afterReboot')}
      <label class="row stacked" class:hit={hit('afterReboot')}>
        <span>{t('settings.afterReboot')}<small>{t('settings.afterRebootHint')}</small></span>
        <select class="ctl" value={s.afterReboot} disabled={lifecycle.busy} onchange={(e) => patchLifecycle({ afterReboot: e.currentTarget.value as AfterReboot })}>
          {#each modes as m (m)}<option value={m}>{t(`settings.afterReboot.${m}`)}</option>{/each}
        </select>
      </label>
    {/if}
  {/if}
  {#if lid.status?.supported && lidAvailable() && row('lidClosed')}
    <label class="row" class:hit={hit('lidClosed')}>
      <span
        >{t('settings.lidClosed')}<small
          >{t('settings.lidClosedHint')}{auto?.platform === 'launchd' ? ` ${t('settings.lidClosedMac')}` : ''}</small
        ><small class="battery"><TriangleAlert size={11} />{t('settings.lidClosedBattery')}</small></span
      >
      <input type="checkbox" class="switch" data-tour="lid-closed" checked={lid.status.enabled} disabled={lid.busy} onchange={(e) => setLid(e.currentTarget)} />
    </label>
    {#if lid.status.error}
      <div class="row warn"><span class="msg"><TriangleAlert size={13} />{t('settings.lidClosedFailed', { error: lid.status.error })}</span></div>
    {:else if lid.status.enabled && !lid.status.active}
      <div class="row warn"><span class="msg"><TriangleAlert size={13} />{t('settings.lidClosedInactive')}</span></div>
    {/if}
  {/if}
  {#if row('uninstall')}
    <div class="row remove" class:hit={hit('uninstall')}>
      <span>{remote ? t('settings.uninstallRemote', { host: target.label }) : t('settings.uninstall')}<small>{t('settings.uninstallHint')}</small></span>
      <button class="btn danger" data-tour="uninstall" onclick={() => app.open('uninstall')}>{t('settings.uninstallButton')}</button>
    </div>
  {/if}
</section>


<style>
  section {
    padding: 10px 0 12px;
    border-bottom: 1px solid var(--border);
  }
  h3 {
    margin: 0 0 8px;
    font-size: var(--fs-xs);
    font-weight: 600;
    color: var(--text-3);
    text-transform: uppercase;
    letter-spacing: 0.04em;
  }
  .row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 16px;
    min-height: 36px;
  }
  .row > span {
    display: flex;
    flex-direction: column;
    min-width: 0;
  }
  small {
    color: var(--text-3);
    font-size: var(--fs-sm);
  }
  .row + .row {
    margin-top: 6px;
  }
  .battery {
    margin-top: 2px;
    color: var(--text-2);
  }
  .battery :global(svg) {
    vertical-align: -1px;
    margin-right: 4px;
    color: var(--st-failed);
  }
  .warn > .msg {
    display: block;
    color: var(--text-2);
    font-size: var(--fs-sm);
  }
  .warn > .msg :global(svg) {
    vertical-align: -2px;
    margin-right: 6px;
    color: var(--st-failed);
  }
  .warn .btn {
    flex-shrink: 0;
  }
  .row.stacked {
    flex-direction: column;
    align-items: stretch;
    gap: 6px;
  }
  .ctl {
    align-self: flex-start;
    width: 260px;
    max-width: 100%;
  }
  .row.remove {
    margin-top: 14px;
  }
  .row > .btn {
    flex-shrink: 0;
  }
  .row.hit {
    margin: 0 -8px;
    padding-left: 8px;
    padding-right: 8px;
    border-radius: var(--radius);
    background: color-mix(in srgb, var(--accent) 10%, transparent);
  }
</style>
