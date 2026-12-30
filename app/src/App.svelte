<script lang="ts">
  import * as CMD from './lib/daemon/tauri-commands';
  import { onMount, untrack } from 'svelte';
  import { app } from './lib/state.svelte';
  import TitleBar from './lib/components/TitleBar.svelte';
  import Sidebar from './lib/components/sidebar/Sidebar.svelte';
  import Workspace from './lib/components/workspace/Workspace.svelte';
  import Overlays from './lib/components/overlays/Overlays.svelte';
  import Toast from './lib/components/ui/Toast.svelte';
  import { offerSwitchboard, switchboard } from './lib/switchboard.svelte';
  import { preload } from './lib/idle';
  import { startNotifications } from './lib/notify/notify';
  import { startPorts } from './lib/ports/ports.svelte';
  import { startCenter } from './lib/notify/notifications.svelte';
  import { followReview, openReviewFromHash } from './lib/review/open';
  import { liveOn, setLiveExpanded } from './lib/git/live.svelte';
  import { api } from './lib/daemon/api';
  import { isTauri } from './lib/platform';
  import { blockStrayMiddlePaste } from './lib/middle-paste';
  import { themeReport } from './lib/terminal/terminal';
  import { colorPalette, customColors, resolvedTheme, saveSettings, setSystemDark, settings } from './lib/settings/settings.svelte';
  import Resizer from './lib/components/ui/Resizer.svelte';
  import Boundary from './lib/components/ui/Boundary.svelte';
  import { PANEL, SIDEBAR, clampWidth, leftBarBounds, leftBarDrag, leftBarMode, leftBarWidth } from './lib/resize';
  import { t } from './lib/i18n.svelte';
  import { startUpdater } from './lib/updater.svelte';
  import { isMainWindow } from './lib/window';
  import { startPresence } from './lib/presence';
  import { startRest } from './lib/daemon/rest';
  import { command } from './lib/commands/commands';
  import { startShortcuts } from './lib/commands/keyboard';
  import { startTextDefaults } from './lib/terminal/textinput';
  import { isPhone, onResume, startLayout, ui } from './lib/mobile/ui.svelte';
  import { phoneOrMobile } from './lib/mobile/phone.svelte';
  import { diag, startDiagnostics } from './lib/diag/diag.svelte';
  import { feedback } from './lib/feedback/feedback.svelte';
  import { escapeTarget } from './lib/overlay-route';
  import { rec } from './lib/record/record-state.svelte';
  import { tour } from './lib/tour/tour.svelte';
  import { isNativeAndroid, native, setNativeOs } from './lib/mobile/native';
  import { closeTop, runBack } from './lib/mobile/back';
  import { isWebLink } from './lib/links';
  import { nativeMenu } from './lib/commands/native-menu';
  import Copy from '@lucide/svelte/icons/copy';

  let sidebarW = $state(clampWidth(settings.sidebarWidth, SIDEBAR));
  let panelW = $state(clampWidth(settings.panelWidth, PANEL));

  function onLeftChange(w: number) {
    const next = leftBarDrag(barIsSidebar, w, sidebarW);
    if (live) setLiveExpanded(next.open);
    if (next.open) sidebarW = next.width;
  }

  function onLeftCommit(w: number) {
    if (barIsSidebar) saveSettings({ sidebarWidth: w });
  }

  let shownAgents = $state(app.view !== 'kanban');
  $effect(() => {
    if (app.view !== 'kanban') shownAgents = true;
  });

  let nativeBars = $state(false);
  $effect(() => {
    const dark = resolvedTheme() === 'dark';
    if (nativeBars) native.systemBars(dark).catch(() => {});
  });
  $effect(() => {
    const theme = resolvedTheme();
    const report = themeReport(theme, customColors(), colorPalette());
    if (app.connected && app.conn.phase === 'connected') app.client && api(app.client).reportTheme(report).catch(() => {});
  });

  $effect(() => {
    const key = app.selectedKey;
    untrack(() => followReview(key));
  });

  const kanban = () => import('./lib/components/kanban/KanbanView.svelte');
  const tourView = () => import('./lib/components/tour/Tour.svelte');
  const liveBar = () => import('./lib/git/LiveBar.svelte');
  const rail = () => import('./lib/components/sidebar/SessionRail.svelte');
  const sidePanel = preload(() => import('./lib/components/panel/SidePanel.svelte'));
  const live = $derived(liveOn());
  const bar = $derived(leftBarMode(app.sidebarOpen, live, app.liveExpanded));
  const barIsSidebar = $derived(bar === 'sidebar');

  $effect(() => {
    tour.setReady(!isPhone());
  });
  $effect(() => {
    tour.setBlocked(!!app.overlay || feedback.open || !!diag.mode || ui.drawer);
  });
  $effect(() => {
    if (tour.ready && app.connected && switchboard.checked && !tour.blocked && tour.pending()) tour.offer();
  });
  $effect(() => {
    if (app.connected && app.conn.phase === 'connected') untrack(() => void offerSwitchboard());
  });
  const browser = () => import('./lib/components/browser/BrowserView.svelte');
  const mobileShell = () => import('./lib/components/mobile/MobileShell.svelte');
  const weakKeyHost = () => import('./lib/components/mobile/WeakKeyHost.svelte');
  const apkHost = () => import('./lib/components/mobile/ApkUpdateHost.svelte');

  const viewOf = () => [app.view, app.overlay, app.selectedKey?.split(':')[0], app.conn.phase].filter(Boolean).join('/');

  onMount(() => {
    const stopDiag = startDiagnostics(viewOf);
    let stopLayout = startLayout();
    app.init().then(() => {
      if (app.mobile && !ui.mobileOs && app.os !== 'web') {
        stopLayout();
        stopLayout = startLayout(true);
      }
      openReviewFromHash();
      if (settings.voiceAutostart && isMainWindow()) import('./lib/voice/voice.svelte').then((m) => m.voice.start());
      if (!ui.mobileOs) void import('./lib/git/live-actions').then((m) => m.restoreLiveReview());
      if (app.mobile && __SELF_UPDATE__) void import('./lib/mobile/apk-update.svelte').then((m) => stops.push(m.startApkUpdater(app.os, onResume)));
    });
    const stops = [startPresence(), startTextDefaults(), stopDiag, startCenter(app), startNotifications(app), startPorts(app), onResume(() => app.wake()), () => stopLayout()];
    if (!ui.mobileOs && isMainWindow()) stops.push(startUpdater());
    stops.push(startShortcuts());
    stops.push(startRest());
    if (isTauri()) followSystemTheme().then((u) => stops.push(u));
    return () => stops.forEach((s) => s());
  });

  async function followSystemTheme(): Promise<() => void> {
    try {
      const { invoke } = await import('@tauri-apps/api/core');
      const platform = await invoke<{ os: string; mobile: boolean }>(CMD.appPlatform);
      if (platform.mobile) return followMobileSystem(platform.os);
      const { getCurrentWindow } = await import('@tauri-apps/api/window');
      const w = getCurrentWindow();
      const theme = await w.theme();
      if (theme) setSystemDark(theme === 'dark');
      return await w.onThemeChanged(({ payload }) => setSystemDark(payload === 'dark'));
    } catch {
      return () => {};
    }
  }

  async function followMobileSystem(os: string): Promise<() => void> {
    setNativeOs(os);
    if (!isNativeAndroid()) return () => {};
    nativeBars = true;
    const dark = await native.systemDark().catch(() => null);
    if (typeof dark === 'boolean') setSystemDark(dark);
    const { onBackButtonPress } = await import('@tauri-apps/api/app');
    const listener = await onBackButtonPress(() => {
      if (!runBack() && !closeTop()) native.minimize().catch(() => {});
    });
    return () => void listener.unregister();
  }

  function onContextMenu(e: MouseEvent) {
    if (e.defaultPrevented) return;
    const target = e.target as Element | null;
    const a = target?.closest?.('a[href]') as HTMLAnchorElement | null;
    if (a && isWebLink(a.href)) {
      e.preventDefault();
      return app.linkMenu(e, a.href);
    }
    const selection = getSelection()?.toString() ?? '';
    const mode = nativeMenu({ tauri: isTauri(), phone: phoneOrMobile() }, target, selection);
    if (mode === 'native') return;
    e.preventDefault();
    if (mode === 'copy') app.openMenu(e, '', [{ label: t('chat.copy'), icon: Copy, run: () => void app.client?.copyText(selection).catch(() => {}) }]);
  }

  function onKey(e: KeyboardEvent) {
    if (tour.phase) return;
    const mod = (e.metaKey || e.ctrlKey) && phoneOrMobile();
    if (mod && e.key.toLowerCase() === 'p') {
      e.preventDefault();
      command('palette').toggle?.();
    } else if (mod && e.key === ',') {
      e.preventDefault();
      command('settings').run();
    } else {
      const top = escapeTarget({ key: e.key, defaultPrevented: e.defaultPrevented, feedback: feedback.open, recording: rec.phase !== 'idle', diag: !!diag.mode, overlay: !!app.overlay });
      if (top === 'feedback') feedback.close();
      else if (top === 'diag') diag.close();
      else if (top === 'overlay' && !(app.os === 'web' && !app.connected && app.overlay === 'connect')) app.closeOverlay();
    }
  }
  const connBanner = preload(() => import('./lib/components/ui/ConnBanner.svelte'), 1000);
</script>

<svelte:window onkeydown={onKey} oncontextmenu={onContextMenu} onmouseupcapture={blockStrayMiddlePaste} />

{#if isPhone()}
  <Boundary name="mobile">{#await mobileShell() then { default: MobileShell }}<MobileShell />{/await}</Boundary>
{:else}
<div class="shell">
  <TitleBar />
  {#await connBanner() then { default: ConnBanner }}<ConnBanner />{/await}
  <div class="body" style:--sidebar-w="min({sidebarW}px, 35vw)" style:--panel-w="min({panelW}px, 45vw)">
    {#if app.view === 'kanban'}
      <Boundary name="kanban">{#await kanban() then { default: KanbanView }}<KanbanView />{/await}</Boundary>
    {/if}
    {#if shownAgents}
    <div class="views" class:hidden={app.view === 'kanban'}>
      {#if bar !== 'none'}
        {#if barIsSidebar}
          <Boundary name="sidebar" width="var(--sidebar-w, 288px)"><Sidebar /></Boundary>
        {:else}
          <Boundary name="rail">{#await rail() then { default: SessionRail }}<SessionRail />{/await}</Boundary>
        {/if}
        <Resizer width={leftBarWidth(barIsSidebar, sidebarW)} bounds={leftBarBounds(barIsSidebar)} side="left" label={t('layout.resizeSidebar')} onchange={onLeftChange} oncommit={onLeftCommit} />
      {/if}
      <main>
        <Boundary name="workspace">
          {#if app.view === 'browser'}
            {#await browser() then { default: BrowserView }}<BrowserView />{/await}
          {:else}
            <Workspace />
          {/if}
        </Boundary>
      </main>
      {#if app.panelOpen && !live && app.view === 'agents' && !/^(graph|worktrees):/.test(app.selectedKey ?? '')}
        <Resizer width={panelW} bounds={PANEL} side="right" label={t('layout.resizePanel')} onchange={(w) => (panelW = w)} oncommit={(w) => saveSettings({ panelWidth: w })} />
        <Boundary name="panel" width="var(--panel-w, 340px)">{#await sidePanel() then { default: SidePanel }}<SidePanel />{/await}</Boundary>
      {/if}
    </div>
    {/if}
  </div>
  {#if live}
    <Boundary name="live">{#await liveBar() then { default: LiveBar }}<LiveBar />{/await}</Boundary>
  {/if}
</div>
{/if}
<Boundary name="overlay" onclose={() => app.open(null)}><Overlays /></Boundary>
{#if tour.phase}
  {#await tourView() then { default: Tour }}<Tour />{/await}
{/if}
{#if app.mobile}{#await weakKeyHost() then { default: WeakKeyHost }}<WeakKeyHost />{/await}{/if}
{#if app.mobile && __SELF_UPDATE__}{#await apkHost() then { default: ApkUpdateHost }}<ApkUpdateHost />{/await}{/if}
<Toast />

<style>
  .shell {
    display: flex;
    flex-direction: column;
    height: 100%;
  }
  .body {
    flex: 1;
    display: flex;
    min-height: 0;
  }
  .views {
    display: contents;
  }
  .views.hidden {
    display: none;
  }
  main {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    background: var(--bg);
  }
</style>
