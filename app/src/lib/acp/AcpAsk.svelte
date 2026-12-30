<script lang="ts">
  import '../i18n/parts/acp.use';
  import Hand from '@lucide/svelte/icons/hand';
  import { t } from '../i18n.svelte';
  import Markdown from '../components/chat/Markdown.svelte';
  import { visible } from '../chat/visible';
  import { askDetails } from './ask';
  import type { Block } from './reduce';
  import type { AcpToolCall } from './types';

  type Ask = Extract<Block, { kind: 'permission' }>;

  let { ask, title, known, busy = false, onanswer }: { ask: Ask; title: string; known?: AcpToolCall; busy?: boolean; onanswer: (optionId: string | null) => void } = $props();

  const summary = $derived.by(() => {
    const o = ask.outcome;
    if (!o) return null;
    if (o.outcome !== 'selected') return t('acp.perm.cancelled');
    const opt = ask.options.find((x) => x.optionId === o.optionId);
    const full = visible(opt?.name ?? o.optionId);
    const name = full.length > 200 ? `${full.slice(0, 200)}…` : full;
    return t(opt?.kind.startsWith('reject') ? 'acp.perm.denied' : 'acp.perm.allowed', { name });
  });
  const plan = $derived.by(() => {
    const c = ask.toolCall;
    if (c?.kind !== 'switch_mode') return '';
    const parts: unknown[] = Array.isArray(c.content) ? c.content : [];
    const text = parts
      .map((x) => {
        const p = x as { type?: unknown; content?: { text?: unknown } } | null;
        return p && p.type === 'content' && typeof p.content?.text === 'string' ? p.content.text : '';
      })
      .join('\n')
      .trim();
    if (text) return text;
    const raw = (c.rawInput as { plan?: unknown } | null | undefined)?.plan;
    return typeof raw === 'string' ? raw.trim() : '';
  });
  const info = $derived(summary ? null : askDetails(ask.toolCall, known, title, plan));
  const primary = $derived(ask.options.find((o) => o.kind === 'allow_once') ?? ask.options.find((o) => o.kind.startsWith('allow')));
</script>

{#if summary}
  <div class="done faint">{summary}{title ? ` · ${title}` : ''}</div>
{:else if info}
  <div class="ask" role="group" aria-label={t('acp.perm.title')} data-ask={ask.reqId}>
    <div class="head"><Hand size={15} /><span class="ttl">{t('acp.perm.title')}</span></div>
    {#if info.title}<div class="what"><span class="from">{t('acp.perm.from')}</span> {info.title}</div>{/if}
    {#if plan}<div class="plan" data-plan><Markdown text={plan} /></div>{/if}
    {#if info.empty}
      <div class="none">{t('acp.perm.none')}</div>
    {:else if info.command || info.cwd || info.text || info.files.length || info.args}
      <div class="info" data-details>
        {#if info.command}<pre class="cmd">{info.command}</pre>{/if}
        {#if info.cwd}<div class="path">{t('acp.perm.cwd', { folder: info.cwd })}</div>{/if}
        {#if info.text}<pre>{info.text}</pre>{/if}
        {#each info.files as f, i (i)}
          <div class="path">{f.path}{#if f.runs.length}<span class="add">+{f.added}</span><span class="del">−{f.removed}</span>{/if}</div>
          {#if f.runs.length}<div class="diff">{#each f.runs as r, j (j)}<pre class={r.kind}>{r.text}</pre>{/each}</div>{/if}
        {/each}
        {#if info.args}<pre>{info.args}</pre>{/if}
      </div>
    {/if}
    {#if info.cut}<div class="none">{t('acp.perm.cut')}</div>{/if}
    <div class="opts">
      {#each ask.options as o (o.optionId)}
        <button class="btn" class:primary={o === primary} class:long={o.name.length > 24} disabled={busy} data-option={o.optionId} onclick={() => onanswer(o.optionId)}>{visible(o.name)}</button>
      {/each}
      <button class="btn" disabled={busy} data-cancel onclick={() => onanswer(null)}>{t('acp.perm.cancel')}</button>
    </div>
  </div>
{/if}

<style>
  .ask {
    min-height: 0;
    display: flex;
    flex-direction: column;
    gap: 8px;
    padding: 10px 12px;
    border: 1px solid var(--state-attention);
    border-radius: var(--radius-lg);
    background: var(--surface);
  }
  .head {
    display: flex;
    align-items: center;
    gap: 6px;
    color: var(--attention-ink);
    font-size: var(--fs-sm);
    font-weight: 600;
  }
  .what {
    font-size: var(--fs-md);
    overflow-wrap: anywhere;
    color: var(--text);
    max-height: 6lh;
    overflow-y: auto;
  }
  .ask > * {
    flex-shrink: 0;
  }
  .from {
    color: var(--text-3);
  }
  .none {
    font-size: var(--fs-sm);
    color: var(--attention-ink);
  }
  .info {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .info > * {
    flex-shrink: 0;
  }
  .info pre {
    margin: 0;
    font: var(--fs-sm)/1.45 var(--mono);
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    color: var(--text-2);
  }
  .info .cmd {
    color: var(--text);
  }
  .path {
    font: var(--fs-sm)/1.45 var(--mono);
    overflow-wrap: anywhere;
    color: var(--text);
  }
  .add {
    color: var(--diff-add);
  }
  .del {
    color: var(--diff-del);
  }
  .path span {
    margin-left: 1ch;
  }
  .diff pre.add,
  .diff pre.del {
    color: var(--text);
    background: var(--diff-add-bg);
  }
  .diff pre.del {
    background: var(--diff-del-bg);
  }
  .plan,
  .info {
    flex-shrink: 1;
    min-height: 40px;
    max-height: 40vh;
    overflow-y: auto;
    overscroll-behavior: contain;
    user-select: text;
    -webkit-user-select: text;
    padding: 8px 10px;
    border: 1px solid var(--border);
    border-radius: var(--radius-md);
    background: var(--bg);
    font-size: var(--fs-sm);
  }
  .opts {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
  }
  .opts .btn {
    max-width: 100%;
    align-items: flex-start;
    height: auto;
    min-height: 28px;
    max-height: 5lh;
    padding-block: 4px;
    overflow-y: auto;
    white-space: normal;
    overflow-wrap: anywhere;
    text-align: left;
  }
  .done {
    font-size: var(--fs-sm);
    text-align: center;
  }
  :global(.phone) .plan,
  :global(.phone) .info {
    max-height: 32vh;
  }
  :global(.phone) .opts .btn {
    min-height: 44px;
    padding-block: 11px;
    flex: 1 1 40%;
    justify-content: center;
  }
  :global(.phone) .opts .btn.long {
    max-height: 5lh;
    padding-block: 7px;
    flex-basis: 100%;
    font-size: var(--fs-md);
  }
  @media (max-height: 700px) {
    :global(.phone) .opts .btn.long {
      max-height: 3lh;
    }
  }
</style>
