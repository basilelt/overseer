<script lang="ts">
  import Check from '@lucide/svelte/icons/check';
  import RefreshCw from '@lucide/svelte/icons/refresh-cw';
  import SendHorizontal from '@lucide/svelte/icons/send-horizontal';
  import SquareTerminal from '@lucide/svelte/icons/square-terminal';
  import { untrack } from 'svelte';
  import { t } from '../../i18n.svelte';
  import { app } from '../../state.svelte';
  import { enterAction } from '../../chat/composer';
  import { cardKey, parsePicker, parsePrompt, PICKER_PROBES_MS, type PromptCard, type PromptOption } from '../../chat/prompt';
  import { visible } from '../../chat/visible';
  import { errorText } from '../../error-text';

  let { lineId, agent, waiting, probe = 0, command = '', onterminal }: { lineId: string; agent: string; waiting: boolean; probe?: number; command?: string; onterminal: () => void } = $props();

  const SETTLE_MS = 450;
  const REREADS = 3;

  let root = $state<HTMLDivElement>();
  let card = $state<PromptCard | null>(null);
  let excerpt = $state('');
  let loading = $state(false);
  let posting = $state(false);
  let settling = $state(false);
  let hidden = $state(false);
  let answer = $state('');
  let picker = $state(false);
  let changed = $state(false);
  let ask = $state<HTMLPreElement>();
  let bound = '';
  let turn = 0;
  let timer: ReturnType<typeof setTimeout> | undefined;

  const sending = $derived(posting || settling);
  const multi = $derived(!!card?.submit);
  const open = $derived((waiting || picker) && !hidden);

  type Screen = { text: string; rows?: number };
  const read = (s: Screen) => (waiting ? parsePrompt : parsePicker)(s.text, agent, s.rows);

  function show(next: PromptCard | null, text: string) {
    card = next;
    excerpt = next ? '' : visible(text).trim().replace(/\n\s*\n+/g, '\n\n');
  }

  async function refresh(settle = false) {
    const mine = ++turn;
    loading = true;
    try {
      const s = await app.api.screen(lineId);
      if (mine !== turn) return;
      changed = false;
      show(read(s), s.text);
      if (settle && !card) hidden = true;
      if (!card) picker = false;
    } catch {
      if (mine === turn) show(null, '');
    } finally {
      loading = false;
    }
  }

  async function unchanged(id: string): Promise<boolean> {
    const seen = cardKey(card);
    const mine = ++turn;
    const s = await app.api.screen(id);
    if (mine !== turn) return false;
    const now = read(s);
    if (now && cardKey(now) === seen) return true;
    show(now, s.text);
    if (now || waiting) changed = true;
    else picker = false;
    return false;
  }

  function later(answered = cardKey(card), left = REREADS) {
    clearTimeout(timer);
    const id = lineId;
    settling = true;
    timer = setTimeout(async () => {
      await refresh(true);
      if (id !== lineId) return;
      if (left > 1 && card && cardKey(card) === answered) later(answered, left - 1);
      else settling = false;
    }, SETTLE_MS);
  }

  $effect(() => {
    const id = lineId;
    const wait = waiting;
    untrack(() => {
      if (id !== bound) {
        bound = id;
        turn++;
        clearTimeout(timer);
        show(null, '');
        answer = '';
        picker = false;
        posting = settling = false;
        changed = false;
      }
      hidden = false;
      if (wait) void refresh();
    });
  });

  $effect(() => {
    if (ask && (card ? card.open : excerpt)) ask.scrollTop = ask.scrollHeight;
  });

  $effect(() => () => clearTimeout(timer));

  $effect(() => {
    if (!probe) return;
    const id = untrack(() => lineId);
    const kind = untrack(() => agent);
    let step = 0;
    let probeTimer: ReturnType<typeof setTimeout> | undefined;
    let live = true;
    const next = () => {
      if (step >= PICKER_PROBES_MS.length) return;
      probeTimer = setTimeout(async () => {
        try {
          const s = await app.api.screen(id);
          const found = parsePicker(s.text, kind, s.rows);
          if (!live || id !== lineId) return;
          if (found) {
            turn++;
            show(found, '');
            changed = false;
            hidden = false;
            picker = true;
            return;
          }
        } catch {
          return;
        }
        next();
      }, PICKER_PROBES_MS[step++]);
    };
    untrack(next);
    return () => {
      live = false;
      clearTimeout(probeTimer);
    };
  });

  async function press(id: string, keys: string[], text?: string) {
    if (text !== undefined) await app.api.keys(id, keys, text);
    else if (keys.length) await app.api.keys(id, keys);
  }

  async function run(fn: (id: string) => Promise<void>) {
    const id = lineId;
    if (sending) return;
    posting = true;
    try {
      if (await unchanged(id)) await fn(id);
    } catch (e) {
      app.notify(errorText(e), 'error');
    } finally {
      if (id === lineId) posting = false;
    }
  }

  function choose(o: PromptOption) {
    return run(async (id) => {
      await press(id, o.keys);
      if (id !== lineId) return;
      if (o.chat) {
        hidden = true;
        root?.closest('.chat')?.querySelector<HTMLTextAreaElement>('.composer textarea')?.focus();
        return;
      }
      later();
    });
  }

  function type(o: PromptOption) {
    const text = answer.trim();
    if (!text) return;
    const form = multi;
    return run(async (id) => {
      await press(id, o.keys, text);
      if (!form) await press(id, ['enter']);
      if (id !== lineId) return;
      answer = '';
      later();
    });
  }

  function onkeydown(e: KeyboardEvent, o: PromptOption) {
    if (enterAction(e, document.documentElement.classList.contains('phone')) !== 'send') return;
    e.preventDefault();
    void type(o);
  }

  function cancel() {
    return run(async (id) => {
      await press(id, ['esc']);
      if (id === lineId) later();
    });
  }
</script>

{#if open}
  <div class="card" role="group" aria-label={t('chat.prompt.title')} bind:this={root}>
    <div class="top">
      <span class="dot"></span>
      <span class="title">{t('chat.prompt.title')}</span>
      <button class="icon-btn" title={t('chat.prompt.refresh')} aria-label={t('chat.prompt.refresh')} disabled={loading} onclick={() => refresh()}><RefreshCw size={13} /></button>
    </div>
    {#if changed}<p class="note" role="status">{t('chat.prompt.changed')}</p>{/if}
    {#if card}
      {#if card.tabs}
        <div class="tabs">
          {#each card.tabs as tab, i (i)}
            <span class="tab" class:done={tab.done} class:current={tab.current} aria-current={tab.current ? 'step' : undefined}>
              {#if tab.done}<Check size={11} />{/if}{tab.label}
            </span>
          {/each}
        </div>
      {/if}
      {#if card.cut}
        <p class="note">{t('chat.prompt.cut')}</p>
        {#if command}<pre class="q">{command}</pre>{/if}
      {/if}
      {#if card.question}<pre class="q" class:long={card.question.split('\n').length > 4} bind:this={ask}>{card.question}</pre>{/if}
      <div class="opts" class:column={!!card.tabs || card.options.some((o) => o.description || o.input)}>
        {#each card.options as o, i (i)}
          {#if o.input}
            <div class="field">
              <textarea rows="1" bind:value={answer} placeholder={o.label.replace(/^\d+\.\s*/, '')} disabled={sending} onkeydown={(e) => onkeydown(e, o)}></textarea>
              <button class="btn primary" title={t('chat.send')} aria-label={t('chat.send')} disabled={sending || !answer.trim()} onclick={() => type(o)}><SendHorizontal size={14} /></button>
            </div>
          {:else if o.chat}
            <button class="btn ghost talk" disabled={sending} onclick={() => choose(o)}>{o.label}</button>
          {:else}
            <button class="btn opt" class:primary={i === 0 && !multi} class:checked={o.checked} role={multi ? 'checkbox' : undefined} aria-checked={multi ? !!o.checked : undefined} disabled={sending} onclick={() => choose(o)}>
              {#if multi}<span class="box">{#if o.checked}<Check size={12} />{/if}</span>{/if}
              <span class="txt">
                <span>{o.label}</span>
                {#if o.description}<span class="desc">{o.description}</span>{/if}
              </span>
            </button>
          {/if}
        {/each}
      </div>
      {#if card.submit || card.cancel}
        <div class="actions">
          {#if card.submit}<button class="btn primary" disabled={sending} onclick={() => choose(card!.submit!)}>{card.submit.label}</button>{/if}
          {#if card.cancel}<button class="btn ghost" disabled={sending} onclick={cancel}>{t('common.cancel')}</button>{/if}
        </div>
      {/if}
    {:else if excerpt}
      <pre class="q" bind:this={ask}>{excerpt}</pre>
    {:else if !loading}
      <p class="faint">{t('chat.prompt.unknown')}</p>
    {/if}
    <button class="btn ghost term" onclick={onterminal}><SquareTerminal size={13} />{t('chat.openTerminal')}</button>
  </div>
{/if}

<style>
  .card {
    display: flex;
    flex-direction: column;
    gap: 8px;
    margin: 0 12px 8px;
    padding: 10px 12px;
    border: 1px solid color-mix(in srgb, var(--state-attention) 45%, var(--border));
    border-radius: var(--radius-lg);
    background: var(--surface);
    max-height: 60vh;
    overflow-y: auto;
  }
  .card > * {
    flex-shrink: 0;
  }
  .top {
    display: flex;
    align-items: center;
    gap: 8px;
  }
  .dot {
    width: 8px;
    height: 8px;
    border-radius: 50%;
    background: var(--state-attention);
  }
  .title {
    flex: 1;
    font-weight: 600;
    font-size: var(--fs-md);
  }
  .q {
    user-select: text;
    -webkit-user-select: text;
    margin: 0;
    max-height: 30vh;
    overflow: auto;
    font: 12px/1.45 var(--mono);
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    color: var(--text-2);
  }
  .card > .q.long {
    flex-shrink: 1;
    min-height: 6em;
  }
  .note {
    color: var(--attention-ink);
  }
  .opts {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
  }
  .opts .btn {
    min-height: 34px;
    max-width: 100%;
    text-align: left;
    white-space: normal;
  }
  .opts.column {
    flex-direction: column;
    flex-wrap: nowrap;
  }
  .opts.column > .btn {
    width: 100%;
  }
  .opt {
    height: auto;
    padding-top: 6px;
    padding-bottom: 6px;
    align-items: flex-start;
    gap: 8px;
  }
  .txt {
    display: flex;
    flex-direction: column;
    gap: 2px;
    min-width: 0;
  }
  .desc {
    font-size: var(--fs-xs);
    font-weight: 400;
    opacity: 0.92;
  }
  .box {
    flex: none;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 14px;
    height: 14px;
    margin-top: 1px;
    border: 1px solid var(--border-strong);
    border-radius: var(--radius-sm);
  }
  .checked .box {
    background: var(--accent);
    border-color: var(--accent);
    color: var(--accent-fg);
  }
  .tabs {
    display: flex;
    flex-wrap: wrap;
    gap: 4px;
  }
  .tab {
    display: inline-flex;
    align-items: center;
    gap: 3px;
    padding: 1px 8px;
    border: 1px solid var(--border);
    border-radius: var(--radius-pill);
    font-size: var(--fs-xs);
    color: var(--text-2);
  }
  .tab.done {
    color: var(--text);
  }
  .tab.current {
    border-color: var(--state-attention);
    background: color-mix(in srgb, var(--state-attention) 15%, transparent);
    color: var(--text);
    font-weight: 600;
  }
  .field {
    width: 100%;
    display: flex;
    align-items: flex-end;
    gap: 6px;
  }
  .field textarea {
    flex: 1;
    min-width: 0;
    min-height: 34px;
    max-height: 30vh;
    padding: 7px 10px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--bg);
    color: var(--text);
    font: inherit;
    font-size: var(--fs-md);
    resize: vertical;
    field-sizing: content;
  }
  .field textarea:focus {
    outline: none;
    border-color: var(--accent);
  }
  .field .btn {
    flex: none;
    min-height: 34px;
  }
  .talk {
    justify-content: flex-start;
  }
  .actions {
    display: flex;
    gap: 6px;
  }
  .term {
    align-self: flex-start;
    gap: 6px;
  }
  p {
    margin: 0;
    font-size: var(--fs-sm);
  }
  :global(.phone) .opts .btn,
  :global(.phone) .field textarea,
  :global(.phone) .actions .btn {
    min-height: 44px;
  }
  :global(.phone) .opts:not(.column) > .btn {
    flex: 1 1 100%;
  }
  :global(.phone) .opts .opt {
    padding-top: 8px;
    padding-bottom: 8px;
  }
</style>
