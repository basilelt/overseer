<script lang="ts">
  import Archive from '@lucide/svelte/icons/archive';
  import FolderPlus from '@lucide/svelte/icons/folder-plus';
  import Megaphone from '@lucide/svelte/icons/megaphone';
  import Plus from '@lucide/svelte/icons/plus';
  import RefreshCw from '@lucide/svelte/icons/refresh-cw';
  import Search from '@lucide/svelte/icons/search';
  import Users from '@lucide/svelte/icons/users';
  import X from '@lucide/svelte/icons/x';
  import { t } from '../../i18n.svelte';
  import { isAgentItem } from '../../agents';
  import { command } from '../../commands/commands';
  import { touchContextMenu } from '../../mobile/touch-menu';
  import { app, type SidebarMode } from '../../state.svelte';
  import { broadcastTo, groupPicker } from '../../workspace/wsactions';
  import WandSparkles from '@lucide/svelte/icons/wand-sparkles';
  import { saveSettings, settings } from '../../settings/settings.svelte';
  import { organizer } from '../../workspace/organize.svelte';
  import { nudgeVisible, unplacedCount } from '../../workspace/organize';
  import SpacesView from './SpacesView.svelte';
  import { preload } from '../../idle';
  import { isPhone } from '../../mobile/ui.svelte';
  import { notesUi } from '../../notes.svelte';

  const statesView = preload(() => import('./StatesView.svelte'));
  const hostSections = () => import('./HostSections.svelte');
  const notesView = () => import('./NotesPopover.svelte');

  const unplaced = $derived(app.connected && app.wsPersistent ? unplacedCount(app.data.lines, app.ws.workspaces, app.projects, app.data.tasks) : 0);
  const nudge = $derived(nudgeVisible(unplaced, settings.organizeNudgeAt));
  let filter = $state('');
  let showArchived = $state(false);
  const modes: { id: SidebarMode; label: () => string }[] = [
    { id: 'workspaces', label: () => t('ws.title') },
    { id: 'status', label: () => t('ws.byStatus') },
  ];
  const phone = $derived(isPhone());
  const listed = $derived(app.listed.filter(isAgentItem).length);
  const selection = $derived([...app.multi]);
  const addMenu = () => [
    { label: t('ws.new'), icon: Plus, run: () => command('ws-new').run() },
    { label: t('ws.rescan'), icon: RefreshCw, run: () => command('rescan-folders').run() },
  ];
</script>

{#snippet wsActions()}
    <button class="icon-btn" title={t('ws.new')} aria-label={t('ws.new')} disabled={!command('ws-new').available()} aria-haspopup="menu" onclick={(e) => app.openMenu(e, t('ws.new'), addMenu())}
      ><Plus size={14} /></button
    >
    <button class="icon-btn" title={t('ws.newFolder')} aria-label={t('ws.newFolder')} disabled={!command('folder-new').available()} onclick={() => command('folder-new').run()}
      ><FolderPlus size={14} /></button
    >
    <button
      class="icon-btn"
      class:active={showArchived}
      title={t('ws.showArchived')}
      aria-label={t('ws.showArchived')}
      aria-pressed={showArchived}
      onclick={() => (showArchived = !showArchived)}><Archive size={14} /></button
    >
{/snippet}

<aside class="sidebar" data-tour="workspaces" use:touchContextMenu>
  <header>
    <div class="modes" role="tablist" aria-label={t('ws.mode')}>
      {#each modes as m (m.id)}
        <button role="tab" title={m.label()} aria-selected={app.sidebarMode === m.id} class:on={app.sidebarMode === m.id} onclick={() => app.setSidebarMode(m.id)}>{m.label()}</button>
      {/each}
    </div>
    {#if app.sidebarMode === 'workspaces'}
      {#if !phone}{@render wsActions()}{/if}
    {:else}
      <span class="count faint">{listed}</span>
    {/if}
  </header>
  <div class="tools">
    <label class="filter">
      <Search size={13} />
      <input bind:value={filter} placeholder={app.sidebarMode === 'workspaces' ? t('ws.filter') : t('sidebar.filter')} aria-label={t('sidebar.filter')} />
    </label>
    {#if phone && app.sidebarMode === 'workspaces'}{@render wsActions()}{/if}
  </div>
  {#if nudge}
    <div class="nudge" data-tour="organize">
      <WandSparkles size={14} />
      <span class="msg">{t('org.nudge', { n: unplaced })}</span>
      <button class="btn" onclick={() => organizer.show()}>{t('org.nudgeAction')}</button>
      <button class="icon-btn" title={t('org.nudgeHide')} aria-label={t('org.nudgeHide')} onclick={() => saveSettings({ organizeNudgeAt: unplaced })}><X size={13} /></button>
    </div>
  {/if}
  {#if app.hosts.length > 1}
    {#await hostSections() then { default: HostSections }}<HostSections {filter} {showArchived} />{/await}
  {:else if app.sidebarMode === 'workspaces'}
    <SpacesView {filter} {showArchived} />
  {:else}
    {#await statesView() then { default: StatesView }}<StatesView {filter} />{/await}
  {/if}
  {#if selection.length > 1}
    <div class="selbar" role="toolbar" aria-label={t('ws.selection', { n: selection.length })}>
      <span class="n">{t('ws.selection', { n: selection.length })}</span>
      <button class="icon-btn" title={t('broadcast.title')} aria-label={t('broadcast.title')} onclick={() => broadcastTo({ kind: 'items', keys: selection })}
        ><Megaphone size={14} /></button
      >
      <button class="icon-btn" title={t('grp.addSelection')} aria-label={t('grp.addSelection')} onclick={(e) => app.openMenu(e, t('grp.addSelection'), groupPicker(selection))}
        ><Users size={14} /></button
      >
      <button class="icon-btn" title={t('common.close')} aria-label={t('common.close')} onclick={() => (app.multi = new Set())}><X size={14} /></button>
    </div>
  {/if}
  {#if notesUi.lineId}
    {#await notesView() then { default: NotesPopover }}<NotesPopover />{/await}
  {/if}
</aside>

<style>
  .sidebar {
    width: var(--sidebar-w, 288px);
    flex: none;
    display: flex;
    flex-direction: column;
    border-right: 1px solid var(--border);
    background: var(--bg-subtle);
    min-height: 0;
    -webkit-touch-callout: none;
  }
  header {
    display: flex;
    align-items: center;
    gap: 2px;
    padding: 10px 10px 8px;
  }
  .modes {
    flex: 1;
    min-width: 0;
    display: flex;
    gap: 2px;
    padding: 2px;
    margin-right: 6px;
    border-radius: var(--radius);
    background: var(--surface-2);
  }
  .modes button {
    flex: 1 1 auto;
    min-width: 0;
    padding: 0 4px;
    overflow: hidden;
    white-space: nowrap;
    text-overflow: ellipsis;
    height: 24px;
    border-radius: var(--radius-sm);
    font-size: var(--fs-sm);
    font-weight: 500;
    color: var(--text-2);
    transition:
      background var(--ease),
      color var(--ease);
  }
  .modes button.on {
    background: var(--surface);
    color: var(--text);
    box-shadow: 0 0 0 1px var(--border);
  }
  .count {
    font-size: var(--fs-sm);
    padding: 0 6px;
    font-variant-numeric: tabular-nums;
  }
  .tools {
    display: contents;
  }
  .filter {
    display: flex;
    align-items: center;
    gap: 6px;
    margin: 0 10px 6px;
    padding: 0 8px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--surface);
    color: var(--text-3);
  }
  .filter:focus-within {
    border-color: var(--accent);
  }
  .filter input {
    flex: 1;
    border: 0;
    padding: 5px 0;
    background: transparent;
    min-width: 0;
  }
  .nudge {
    display: flex;
    align-items: center;
    gap: 6px;
    margin: 0 10px 6px;
    padding: 6px 4px 6px 8px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--surface);
    color: var(--text-2);
    font-size: var(--fs-sm);
  }
  .nudge .msg {
    flex: 1;
    min-width: 0;
    line-height: 1.3;
  }
  .nudge .btn {
    flex: none;
    padding: 2px 8px;
    font-size: var(--fs-sm);
  }
  .selbar {
    display: flex;
    align-items: center;
    gap: 2px;
    margin: 0 8px 8px;
    padding: 4px 4px 4px 10px;
    border-radius: var(--radius);
    background: var(--surface);
    box-shadow: var(--shadow);
  }
  .n {
    flex: 1;
    font-size: var(--fs-sm);
    font-weight: 500;
  }
  :global(:root.phone) header {
    padding: 10px 12px 8px;
  }
  :global(:root.phone) .modes {
    margin-right: 0;
    padding: 3px;
    border-radius: var(--radius-lg);
  }
  :global(:root.phone) .modes button {
    flex: 1 1 0;
    height: 40px;
    border-radius: var(--radius-md);
    font-size: var(--fs-lg);
  }
  :global(:root.phone) .tools {
    display: flex;
    align-items: center;
    gap: 2px;
    margin: 0 8px 8px 12px;
  }
  :global(:root.phone) .filter {
    flex: 1;
    min-width: 0;
    margin: 0 4px 0 0;
    border-radius: var(--radius-lg);
  }
  :global(:root.phone) .filter input {
    padding: 0;
  }

</style>
