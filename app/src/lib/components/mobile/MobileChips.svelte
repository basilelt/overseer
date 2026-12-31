<script lang="ts">
  import '../../i18n/parts/mobile.use';
  import { untrack } from 'svelte';
  import Plus from '@lucide/svelte/icons/plus';
  import PanelRight from '@lucide/svelte/icons/panel-right';
  import Globe from '@lucide/svelte/icons/globe';
  import GitCompare from '@lucide/svelte/icons/git-compare';
  import GitBranch from '@lucide/svelte/icons/git-branch';
  import FolderTree from '@lucide/svelte/icons/folder-tree';
  import { t } from '../../i18n.svelte';
  import { app } from '../../state.svelte';
  import { tabLabel } from '../../tabs/tab-label';
  import { closeTabKey, command, selectTabKey } from '../../commands/commands';
  import { endsSession, tabInfo, type TabInfo } from '../../tabs/tabs';
  import { activeTabs, workspace } from '../../workspace/workspace.svelte';
  import { longPress } from '../../mobile/longpress';
  import Pin from '@lucide/svelte/icons/pin';
  import PinOff from '@lucide/svelte/icons/pin-off';
  import X from '@lucide/svelte/icons/x';
  import type { MenuItem } from '../../commands/menu';
  import AgentGlyph from '../ui/AgentGlyph.svelte';
  import { ui } from '../../mobile/ui.svelte';
  import MessageSquare from '@lucide/svelte/icons/message-square';
  import SquareTerminal from '@lucide/svelte/icons/square-terminal';
  import { chatCapable } from '../../chat/viewmode';
  import { modeOf, setMode } from '../../chat/viewmode.svelte';
  import { pages } from '../../session/session-pages.svelte';
  import { waitingRow } from '../../session/acp-rows';
  import { STATE_COLOR } from '../../workspace/ws-color';
  import { itemTarget } from '../../review/open';
  import { errorText } from '../../error-text';

  const tabs = $derived(activeTabs(workspace.layout).map((k) => tabInfo(k, app.items)).filter((x): x is TabInfo => !!x));
  const canPanel = $derived(!!itemTarget(app.selected?.key));
  const web = $derived(app.selected ? pages.byKey[app.selected.key] : undefined);
  const chatItem = $derived(app.selected && chatCapable(app.selected) ? app.selected : null);
  const inChat = $derived(chatItem ? modeOf(chatItem) === 'chat' : false);
  let strip: HTMLDivElement | undefined = $state();

  const label = (tab: TabInfo) => tabLabel(tab);

  function chipMenu(e: PointerEvent, tab: TabInfo) {
    const line = tab.item?.lineId ? app.data.lines.find((l) => l.line.id === tab.item?.lineId) : undefined;
    const items: MenuItem[] = [];
    if (line?.local) {
      const pinned = !!line.local.pinned;
      items.push({
        label: t(pinned ? 'action.unpin' : 'action.pin'),
        icon: pinned ? PinOff : Pin,
        run: () => void app.api.pin(line.line.id, !pinned).catch((err) => app.notify(errorText(err), 'error')),
      });
    }
    items.push({ label: t('common.close'), icon: X, run: () => (endsSession(tab.key, app.items, app.data.terms) ? app.open('closeTab', tab.key) : closeTabKey(tab.key, true, true)) });
    navigator.vibrate?.(10);
    app.openMenu(e, label(tab), items);
  }

  let more = $state({ start: false, end: false });

  function measure() {
    if (!strip) return;
    const start = strip.scrollLeft > 1;
    const end = strip.scrollLeft + strip.clientWidth < strip.scrollWidth - 1;
    if (start !== more.start || end !== more.end) more = { start, end };
  }

  function reveal(key: string | null) {
    if (!strip || !key) return;
    strip.querySelector<HTMLElement>(`[data-key="${CSS.escape(key)}"]`)?.scrollIntoView({ block: 'nearest', inline: 'center' });
    measure();
  }

  $effect(() => {
    const key = app.selectedKey;
    untrack(() => reveal(key));
  });

  $effect(() => {
    void tabs.length;
    untrack(measure);
  });
</script>

<svelte:window onresize={() => reveal(app.selectedKey)} />

<div class="chips" data-tour="tabs">
  <div class="strip" class:more-start={more.start} class:more-end={more.end} role="tablist" aria-label={t('mobile.shell.tabs')} bind:this={strip} onscroll={measure}>
    {#each tabs as tab (tab.key)}
      <button role="tab" class="chip" class:on={tab.key === app.selectedKey} aria-selected={tab.key === app.selectedKey} data-key={tab.key} use:longPress={(e) => chipMenu(e, tab)} onclick={() => selectTabKey(tab.key)}>
        {#if tab.item}
          <span class="dot" style:background={STATE_COLOR[tab.item.state]}></span>
          <AgentGlyph agent={tab.item.kind} size={13} />
        {:else if tab.kind === 'browser'}<Globe size={13} />
        {:else if tab.kind === 'review'}<GitCompare size={13} />
        {:else if tab.kind === 'graph'}<GitBranch size={13} />
        {:else if tab.kind === 'worktrees'}<FolderTree size={13} />
        {/if}
        {#if waitingRow(tab.key, app.data.acp)}<span class="dot" style:background={STATE_COLOR.attention}></span>{/if}
        <span class="label">{label(tab)}</span>
      </button>
    {/each}
  </div>
  {#if web?.pages.length && app.selected}
    {@const key = app.selected.key}
    <button class="icon-btn side" class:active={web.open} aria-label={t('web.toggle')} title={t('web.toggle')} aria-pressed={web.open} onclick={() => pages.setOpen(key, !web.open)}><Globe size={18} /></button>
  {/if}
  {#if chatItem}
    <button class="icon-btn side" data-tour="view-toggle" aria-label={t(inChat ? 'chat.terminal' : 'chat.chat')} title={t(inChat ? 'chat.terminal' : 'chat.chat')} onclick={() => setMode(chatItem, inChat ? 'terminal' : 'chat')}>
      {#if inChat}<SquareTerminal size={18} />{:else}<MessageSquare size={18} />{/if}
    </button>
  {/if}
  <button class="icon-btn side" data-tour="new-session" aria-label={t('mobile.shell.newSession')} disabled={!app.connected} onclick={() => command('palette').run()}><Plus size={18} /></button>
  <button class="icon-btn side" data-tour="panel" class:active={ui.panel} aria-label={t('mobile.shell.activity')} aria-pressed={ui.panel} disabled={!canPanel} onclick={() => (ui.panel = !ui.panel)}
    ><PanelRight size={18} /></button
  >
</div>

<style>
  .chips {
    display: flex;
    align-items: center;
    gap: 2px;
    padding: 6px 4px 6px 8px;
    border-bottom: 1px solid var(--border);
    background: var(--bg-subtle);
  }
  .strip {
    flex: 1;
    min-width: 0;
    display: flex;
    gap: 6px;
    overflow-x: auto;
    scrollbar-width: none;
    scroll-snap-type: x proximity;
    scroll-padding-inline: 16px;
    padding-inline-end: 4px;
  }
  .strip.more-end {
    -webkit-mask-image: linear-gradient(to right, var(--black) calc(100% - 28px), transparent);
    mask-image: linear-gradient(to right, var(--black) calc(100% - 28px), transparent);
  }
  .strip.more-start {
    -webkit-mask-image: linear-gradient(to right, transparent, var(--black) 28px);
    mask-image: linear-gradient(to right, transparent, var(--black) 28px);
  }
  .strip.more-start.more-end {
    -webkit-mask-image: linear-gradient(to right, transparent, var(--black) 28px, var(--black) calc(100% - 28px), transparent);
    mask-image: linear-gradient(to right, transparent, var(--black) 28px, var(--black) calc(100% - 28px), transparent);
  }
  .strip::-webkit-scrollbar {
    display: none;
  }
  .chip {
    flex: none;
    display: inline-flex;
    align-items: center;
    gap: 6px;
    max-width: min(220px, calc(100% - 56px));
    min-height: 36px;
    padding: 0 12px;
    border: 1px solid var(--border);
    border-radius: var(--radius-2xl);
    background: var(--surface);
    color: var(--text-2);
    font-size: var(--fs-md);
    scroll-snap-align: center;
    -webkit-touch-callout: none;
    user-select: none;
    -webkit-user-select: none;
  }
  .chip.on {
    border-color: var(--accent);
    background: var(--accent-soft);
    color: var(--text);
  }
  .label {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .dot {
    width: 7px;
    height: 7px;
    border-radius: 50%;
    flex: none;
  }
  .side {
    flex: none;
    width: 44px;
    height: 44px;
  }
  @media (max-height: 500px) and (min-width: 560px) {
    :global(:root.kb) .chips {
      display: none;
    }
  }
</style>
