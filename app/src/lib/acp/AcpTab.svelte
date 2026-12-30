<script lang="ts" module>
  import { Drafts } from '../drafts';
  import { KEY_DRAFTS_ACP } from '../storage';
  import { daemonErrorText } from '../error-text';

  const drafts = new Drafts(KEY_DRAFTS_ACP);

  export const STEP = 120;
</script>

<script lang="ts">
  import '../i18n/parts/acp.use';
  import ArrowDown from '@lucide/svelte/icons/arrow-down';
  import ChevronRight from '@lucide/svelte/icons/chevron-right';
  import Play from '@lucide/svelte/icons/play';
  import SendHorizontal from '@lucide/svelte/icons/send-horizontal';
  import Square from '@lucide/svelte/icons/square';
  import OctagonX from '@lucide/svelte/icons/octagon-x';
  import { onMount, tick, untrack } from 'svelte';
  import { onPresence, presence } from '../presence';
  import { armSilence } from './silence';
  import { enterAction } from '../chat/composer';
  import { clearComposerHeight, reportComposerHeight } from '../chat/composer-height';
  import { visible as progressVisible } from '../chat/progress';
  import Entry from '../components/chat/Entry.svelte';
  import RunProgress from '../components/chat/RunProgress.svelte';
  import Markdown from '../components/chat/Markdown.svelte';
  import { t, type Key } from '../i18n.svelte';
  import { isPhone } from '../mobile/ui.svelte';
  import { app } from '../state.svelte';
  import type { TabInfo } from '../tabs/tabs';
  import AcpAsk from './AcpAsk.svelte';
  import { acpFeed, titleOf } from './acp.svelte';
  import { acpApi } from './api';
  import { openDelegated } from './open';
  import { entryOf, settled } from './entries';
  import { acpProgress } from './progress';
  import { acpKids, refreshAcpKids } from './children.svelte';
  import { delegations, live as liveDelegations } from '../panel/delegations';
  import { visibleClock } from '../visible-clock';
  import { pendingAsks, type Block } from './reduce';
  import type { AcpToolCall } from './types';

  let { tabKey, tab, focused }: { tabKey: string; tab: TabInfo; focused: boolean } = $props();

  let shown = $state(STEP);
  let following = $state(true);
  let scroller = $state<HTMLDivElement>();
  let root = $state<HTMLDivElement>();
  let box = $state<HTMLTextAreaElement>();
  let text = $state('');
  let sending = $state(false);
  let answering = $state(false);
  let acting = $state(false);
  let silentSecs = $state(0);
  let shownWindow = $state(presence().visible);

  const id = $derived(tab.arg);
  const phone = $derived(isPhone());
  const feed = $derived(acpFeed(id, acpApi));
  const session = $derived(feed.session);
  const view = $derived(feed.view);
  const phaseOf = $derived(session?.state ?? 'starting');
  const name = $derived(session ? (session.name ?? session.agent) : '');
  const title = $derived(session ? titleOf({ title: view.title ?? session.title, name: session.name, agent: session.agent }) : t('tabs.acp'));
  const live = $derived(phaseOf === 'ready' || phaseOf === 'busy');
  const asks = $derived(phaseOf !== 'stopped' && phaseOf !== 'failed' ? pendingAsks(view) : []);
  const busy = $derived(phaseOf === 'busy' || (live && view.busy));
  const canSend = $derived(phaseOf === 'ready' || phaseOf === 'busy' || phaseOf === 'stopped' || phaseOf === 'failed');
  const delegated = $derived(delegations(app.data.tasks, session ? { id: session.id } : undefined, acpKids.list));
  const kidsSig = $derived(app.data.tasks.reduce((n, x) => (x.parentId === session?.id ? n + x.id + x.status : n), ''));
  const progress = $derived(acpProgress(view, session, delegated));
  const showProgress = $derived(progressVisible(progress, busy, phaseOf === 'busy' || phaseOf === 'ready'));
  const modes = $derived(session?.modes?.availableModes ?? []);
  const mode = $derived(view.mode ?? session?.modes?.currentModeId ?? '');
  const visible = $derived(view.blocks.slice(Math.max(0, view.blocks.length - shown)));
  const hidden = $derived(view.blocks.length - visible.length);
  const dot = $derived(asks.length || phaseOf === 'auth_required' ? 'input' : phaseOf === 'busy' ? 'busy' : phaseOf === 'ready' ? 'idle' : phaseOf === 'failed' ? 'failed' : phaseOf === 'starting' ? 'paused' : 'ended');

  $effect(() => feed.attach());

  const KIDS_POLL_MS = 5000;
  const kidsLive = $derived(liveDelegations(delegated) > 0);
  $effect(() => {
    const sid = session?.id;
    const active = kidsLive;
    void kidsSig;
    if (!sid || !app.client) return;
    untrack(() => void refreshAcpKids(acpApi));
    if (!active) return;
    return visibleClock(() => void refreshAcpKids(acpApi), KIDS_POLL_MS);
  });

  onMount(() => onPresence((p) => (shownWindow = p.visible)));

  $effect(() => {
    const at = feed.activityAt;
    untrack(() => (silentSecs = 0));
    if (!busy || asks.length || !shownWindow || !focused || !at || !feed.synced || feed.offline) return;
    return armSilence(at, Date.now, (s) => (silentSecs = s));
  });

  $effect(() => {
    const k = id;
    text = drafts.get(k) ?? '';
    shown = STEP;
    following = true;
  });
  $effect(() => {
    drafts.set(id, text);
  });
  $effect(() => {
    const back = feed.returned;
    if (!back) return;
    feed.returned = null;
    text = untrack(() => before(back, text));
  });

  let phase = app.conn.phase;
  $effect(() => {
    const p = app.conn.phase;
    const was = phase;
    phase = p;
    if (p === 'connected' && was !== 'connected')
      untrack(() => {
        feed.wake();
        void feed.refresh();
      });
  });

  const askCall = (a: Extract<Block, { kind: 'permission' }>): AcpToolCall | undefined => {
    const at = a.toolCall ? view.tools.get(a.toolCall.toolCallId) : undefined;
    const b = at === undefined ? undefined : view.blocks[at];
    return b?.kind === 'tool' ? b.call : undefined;
  };
  const askTitle = (a: Extract<Block, { kind: 'permission' }>): string => a.toolCall?.title || askCall(a)?.title || '';

  const row = $derived(app.data.acp?.find((r) => r.id === id));
  $effect(() => {
    if (row && session && (row.state !== session.state || !!row.needsInput !== !!session.needsInput)) untrack(() => feed.wake());
  });

  $effect(() => {
    view.cursor;
    silentSecs;
    if (untrack(() => following)) void stick();
  });

  $effect(() => {
    if (!scroller || typeof ResizeObserver === 'undefined') return;
    const ro = new ResizeObserver(() => {
      if (following) void stick();
    });
    ro.observe(scroller);
    return () => ro.disconnect();
  });

  async function stick() {
    await tick();
    if (scroller) scroller.scrollTop = scroller.scrollHeight;
  }

  function onscroll() {
    const el = scroller;
    if (el) following = el.scrollHeight - el.scrollTop - el.clientHeight < 48;
  }

  async function reveal(blockId: string) {
    if (openDelegated(blockId)) return;
    const find = () => scroller?.querySelector<HTMLElement>(`#agent-${CSS.escape(blockId)}`);
    if (!find()) {
      shown = view.blocks.length;
      await tick();
    }
    find()?.dispatchEvent(new CustomEvent('reveal'));
  }

  function jump() {
    following = true;
    void stick();
  }

  async function earlier() {
    const el = scroller;
    const h = el?.scrollHeight ?? 0;
    shown += STEP;
    await tick();
    if (el) el.scrollTop += el.scrollHeight - h;
  }

  async function run(f: () => Promise<unknown>) {
    acting = true;
    try {
      await f();
    } catch (e) {
      app.notify(t('acp.action.failed', { reason: daemonErrorText(e) }), 'error');
    } finally {
      acting = false;
    }
  }

  async function submit() {
    const body = text.trim();
    if (!body || !canSend || busy || sending) return;
    sending = true;
    try {
      await feed.send(body);
      if (text.trim() === body) text = '';
      drafts.delete(id);
      following = true;
    } catch (e) {
      app.notify(t('acp.action.failed', { reason: daemonErrorText(e) }), 'error');
    } finally {
      sending = false;
    }
  }

  async function cancel() {
    const [f, at] = [feed, id];
    await f.cancel();
    if (!f.returned || f.attached) return;
    drafts.set(at, before(f.returned, drafts.get(at) ?? ''));
    f.returned = null;
  }

  const before = (back: string, typed: string) => (typed.trim() ? `${back}\n${typed}` : back);

  async function answer(reqId: string, optionId: string | null) {
    answering = true;
    try {
      await feed.answer(reqId, optionId);
    } catch (e) {
      app.notify(t('acp.perm.failed', { reason: daemonErrorText(e) }), 'error');
    } finally {
      answering = false;
    }
  }

  function onkeydown(e: KeyboardEvent) {
    if (e.key === 'Escape' && busy) {
      e.preventDefault();
      void run(cancel);
      return;
    }
    if (enterAction(e, phone) === 'send') {
      e.preventDefault();
      void submit();
    }
  }

  let sized = 0;
  $effect(() => {
    text;
    const el = box;
    if (!el) return;
    cancelAnimationFrame(sized);
    sized = requestAnimationFrame(() => {
      el.style.height = 'auto';
      el.style.height = `${Math.min(el.scrollHeight, Math.round(window.innerHeight * 0.4))}px`;
    });
  });

  $effect(() => {
    const el = root;
    if (!el || typeof ResizeObserver === 'undefined') return;
    const key = Symbol('acp-composer');
    const ro = new ResizeObserver(() => reportComposerHeight(key, el.offsetHeight));
    ro.observe(el);
    return () => {
      ro.disconnect();
      clearComposerHeight(key);
    };
  });

  onMount(() => () => cancelAnimationFrame(sized));

  $effect(() => {
    if (focused && !phone && canSend && box && document.activeElement === document.body) untrack(() => box?.focus({ preventScroll: true }));
  });

  const endText = (b: Extract<Block, { kind: 'end' }>): string => {
    if (b.stopReason === 'interrupted' || b.stopReason === 'taken_back') return t(`acp.end.${b.stopReason}`);
    if (b.error) return t('acp.end.error', { error: b.error });
    const key = `acp.end.${b.stopReason}` as Key;
    return key === 'acp.end.cancelled' || key === 'acp.end.refusal' || key === 'acp.end.max_tokens' || key === 'acp.end.max_turn_requests' ? t(key) : b.stopReason;
  };
</script>

<div class="chat acp" class:phone data-acp={id}>
  {#if !feed.gone}
    <header class="head">
      <span class="state {dot}" title={t(`acp.state.${phaseOf}` as Key)}></span>
      <span class="status">{asks.length ? t('acp.state.needsInput') : t(`acp.state.${phaseOf}` as Key)}</span>
      {#if session}<span class="name faint" title={session.cwd}>{title}</span>{/if}
      <span class="grow"></span>
      {#if modes.length > 1}
        <select class="mode" aria-label={t('acp.mode')} value={mode} disabled={acting || phaseOf !== 'ready'} onchange={(e) => run(() => feed.setMode((e.currentTarget as HTMLSelectElement).value))}>
          {#each modes as m (m.id)}<option value={m.id}>{m.name}</option>{/each}
        </select>
      {/if}
      {#if session && phaseOf !== 'stopped' && phaseOf !== 'failed'}
        <button class="icon-btn" title={t('acp.stopAgent')} aria-label={t('acp.stopAgent')} disabled={acting} onclick={() => run(() => feed.stop())}><OctagonX size={14} /></button>
      {/if}
    </header>
  {/if}

  {#if feed.gone}
    <div class="empty"><p class="muted">{t('acp.gone')}</p></div>
  {:else}
    <div class="list" bind:this={scroller} {onscroll} role="log" aria-live="polite">
      {#if hidden > 0}<button class="earlier" onclick={earlier}>{t('acp.earlier')}</button>{/if}
      {#if !feed.loaded && !feed.offline}
        <p class="note faint">{t('acp.loading')}</p>
      {:else if !view.blocks.length && phaseOf === 'starting'}
        <p class="note faint">{t('acp.starting', { name: name || t('tabs.acp') })}</p>
      {:else if !view.blocks.length}
        <p class="note faint">{t('acp.empty')}</p>
      {/if}
      {#each visible as b (b.id)}
        {#if b.kind === 'thought'}
          <details class="item thought"><summary><ChevronRight size={12} />{t('acp.thinking')}</summary><Markdown text={b.text} /></details>
        {:else if b.kind === 'permission'}
          {#if b.outcome}<div class="item"><AcpAsk ask={b} title={askTitle(b)} onanswer={() => {}} /></div>{/if}
        {:else if b.kind === 'end'}
          <div class="item note faint">{endText(b)}</div>
        {:else if b.kind === 'error'}
          <div class="item note err">{b.text}</div>
        {:else}
          {@const raw = entryOf(b)}
          {@const entry = raw ? settled(raw, !session || busy) : raw}
          {#if entry}<div class="item {entry.kind}" data-id={b.id}><Entry {entry} showModel={false} /></div>{/if}
        {/if}
      {/each}
      {#if busy && silentSecs && !asks.length && !feed.offline}<div class="item note faint" role="status">{t('acp.silent', { secs: silentSecs })}</div>{/if}
    </div>
    {#if !following}
      <button class="jump" aria-label={t('chat.toBottom')} onclick={jump}><ArrowDown size={14} /></button>
    {/if}

    {#if showProgress}{#key tabKey}<RunProgress {progress} lineId={tabKey} onreveal={reveal} />{/key}{/if}

    {#if asks.length}
      <div class="asks" class:many={asks.length > 1}>
        {#each asks as a (a.reqId)}
          <div class="dock"><AcpAsk ask={a} title={askTitle(a)} known={askCall(a)} busy={answering} onanswer={(o) => answer(a.reqId, o)} /></div>
        {/each}
      </div>
    {/if}

    {#if feed.offline}
      <div class="banner" role="status">{t('acp.offline')}</div>
    {/if}
    {#if session?.state === 'failed'}
      <div class="banner bad" role="alert">
        <p>{session.error ?? t('acp.failed')}</p>
        {#if session.stderr?.length}<pre aria-label={t('acp.stderr')}>{session.stderr.join('\n')}</pre>{/if}
        <button class="btn primary" disabled={acting} onclick={() => run(() => feed.resume())}><Play size={13} />{t('acp.resume')}</button>
      </div>
    {:else if session?.state === 'stopped'}
      <div class="banner">
        {#if session.error && session.error !== session.turnError}<p class="why">{t('acp.stoppedError', { error: session.error })}</p>{/if}
        <p>{t('acp.stopped')}</p>
        <button class="btn primary" disabled={acting} onclick={() => run(() => feed.resume())}><Play size={13} />{t('acp.resume')}</button>
      </div>
    {:else if session?.state === 'auth_required'}
      <div class="banner">
        <p>{t('acp.auth')}</p>
        <div class="row">
          {#each session.authMethods ?? [] as m (m.id)}
            <button class="btn primary" disabled={acting} title={m.description ?? ''} onclick={() => run(() => feed.authenticate(m.id))}>{m.name}</button>
          {/each}
        </div>
      </div>
    {/if}

    {#if session?.unsent && !busy && phaseOf !== 'starting'}
      <div class="banner" role="status">
        <p>{session.state === 'ready' && session.turnError ? t('acp.unsentWhy', { error: session.turnError }) : t('acp.unsent')}</p>
        <button class="btn" disabled={acting} onclick={() => run(cancel)}>{t('acp.unsent.edit')}</button>
      </div>
    {/if}

    <div class="composer" bind:this={root}>
      <div class="box">
        <textarea bind:this={box} bind:value={text} rows="1" placeholder={t('acp.placeholder')} {onkeydown} spellcheck="true"></textarea>
        {#if busy}
          <button class="send stop" title={t('acp.cancel')} aria-label={t('acp.cancel')} disabled={acting} onpointerdown={(e) => e.preventDefault()} onclick={() => run(cancel)}><Square size={14} /></button>
        {:else}
          <button class="send" title={t('acp.send')} aria-label={t('acp.send')} disabled={!canSend || sending || !text.trim()} onpointerdown={(e) => e.preventDefault()} onclick={submit}><SendHorizontal size={16} /></button>
        {/if}
      </div>
    </div>
  {/if}
</div>

<style>
  .chat {
    position: relative;
    flex: 1;
    min-height: 0;
    display: flex;
    flex-direction: column;
    background: var(--bg);
  }
  .head {
    display: flex;
    align-items: center;
    gap: 6px;
    flex-shrink: 0;
    min-height: 36px;
    padding: 2px 8px 2px 12px;
    border-bottom: 1px solid var(--border);
    font-size: var(--fs-sm);
  }
  .state {
    flex-shrink: 0;
    width: 8px;
    height: 8px;
    border-radius: 50%;
    background: var(--state-closed);
  }
  .state.input {
    background: var(--state-attention);
  }
  .state.busy {
    background: var(--state-running);
  }
  .state.paused {
    background: var(--state-paused);
  }
  .state.idle {
    background: var(--state-open);
  }
  .state.failed {
    background: var(--st-failed);
  }
  .state.ended {
    background: transparent;
    box-shadow: inset 0 0 0 1px var(--state-closed);
  }
  .status {
    color: var(--text-2);
    white-space: nowrap;
  }
  .name {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .grow {
    flex: 1;
  }
  .mode {
    max-width: 40%;
    min-height: 26px;
    padding: 0 6px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--surface);
    color: var(--text);
    font: var(--fs-sm) var(--font);
    text-overflow: ellipsis;
  }
  .phone .head :global(.icon-btn),
  .phone .mode {
    min-width: var(--touch);
    min-height: var(--touch);
  }
  .phone .name {
    display: none;
  }
  .list {
    flex: 1;
    min-height: 0;
    overflow: hidden auto;
    overscroll-behavior: contain;
    user-select: text;
    -webkit-user-select: text;
    padding: 12px 16px 16px;
    display: flex;
    flex-direction: column;
    gap: 10px;
  }
  .phone .list {
    padding: 10px 10px 12px;
  }
  .item {
    max-width: 920px;
    width: 100%;
    margin: 0 auto;
    min-width: 0;
  }
  .thought {
    color: var(--text-3);
    font-size: var(--fs-sm);
  }
  .thought summary {
    display: flex;
    align-items: center;
    gap: 4px;
    cursor: pointer;
    list-style: none;
  }
  .thought[open] summary :global(svg) {
    transform: rotate(90deg);
  }
  .note {
    margin: 12px auto;
    font-size: var(--fs-sm);
    text-align: center;
  }
  .err {
    color: var(--st-failed);
  }
  .earlier {
    align-self: center;
    min-height: 30px;
    padding: 0 12px;
    border: 1px solid var(--border);
    border-radius: var(--radius-pill);
    background: var(--surface);
    color: var(--text-2);
    font-size: var(--fs-sm);
    cursor: pointer;
  }
  .jump {
    position: absolute;
    right: 16px;
    bottom: 84px;
    display: grid;
    place-items: center;
    width: 32px;
    height: 32px;
    border: 0;
    border-radius: var(--radius-pill);
    background: var(--surface);
    color: var(--text);
    box-shadow: var(--shadow);
    cursor: pointer;
    z-index: 4;
  }
  .empty {
    flex: 1;
    display: grid;
    place-items: center;
  }
  .asks {
    min-height: 0;
    display: flex;
    flex-direction: column;
    max-height: 75%;
    overflow-y: auto;
    overscroll-behavior: contain;
  }
  .dock {
    display: flex;
    flex-direction: column;
    min-height: 0;
    padding: 8px 12px 0;
    border-top: 1px solid var(--border);
  }
  .many .dock {
    flex-shrink: 0;
  }
  .banner {
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: 8px;
    padding: 8px 12px;
    border-top: 1px solid var(--border);
    font-size: var(--fs-sm);
    color: var(--text-2);
  }
  .banner p {
    margin: 0;
  }
  .banner.bad p,
  .banner .why {
    color: var(--st-failed);
  }
  .banner pre {
    margin: 0;
    padding: 6px 8px;
    width: 100%;
    max-height: 120px;
    overflow: auto;
    border-radius: var(--radius);
    background: var(--bg-subtle);
    font: var(--fs-sm)/1.4 var(--mono);
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }
  .row {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
  }
  .composer {
    padding: 8px 12px 10px;
    border-top: 1px solid var(--border);
    background: var(--bg);
  }
  .box {
    display: flex;
    align-items: flex-end;
    gap: 6px;
    padding: 4px 4px 4px 10px;
    border: 1px solid var(--border);
    border-radius: var(--radius-lg);
    background: var(--surface);
  }
  .box:focus-within {
    border-color: var(--border-strong);
    box-shadow: 0 0 0 3px var(--accent-soft);
  }
  textarea {
    flex: 1;
    min-width: 0;
    min-height: 32px;
    max-height: 40vh;
    padding: 6px 2px;
    border: 0;
    outline: 0;
    resize: none;
    background: none;
    color: var(--text);
    font: var(--fs-lg)/1.45 var(--font);
  }
  .send {
    flex-shrink: 0;
    display: grid;
    place-items: center;
    width: 32px;
    height: 32px;
    border: 0;
    border-radius: var(--radius);
    background: var(--accent-solid);
    color: var(--accent-fg);
    cursor: pointer;
  }
  .send.stop {
    background: var(--st-failed);
  }
  .send:disabled {
    background: var(--surface-active);
    color: var(--text-3);
    cursor: default;
  }
  .phone .send {
    width: 44px;
    height: 44px;
  }
  .phone textarea {
    font-size: var(--fs-xl);
  }
</style>
