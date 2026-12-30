<script lang="ts">
  import Copy from '@lucide/svelte/icons/copy';
  import Check from '@lucide/svelte/icons/check';
  import { t } from '../../i18n.svelte';
  import { cachedHighlight, highlightCode } from '../../review/highlight';
  import { watchNear } from '../../review/window';
  import { copyFlash } from '../../chat/copy-flash';

  // A block that is still being written would be read again from its start at every new line.
  const SETTLE_MS = 300;

  let { code, lang = '' }: { code: string; lang?: string } = $props();

  let html = $state<string | null>(null);
  let copied = $state(false);
  let el = $state<HTMLDivElement>();
  let shown = '';

  $effect(() => {
    const c = code;
    const l = lang;
    const node = el;
    let live = true;
    html = l ? cachedHighlight(c, l) : null;
    if (!node || html !== null || !l || c.length >= 60_000) return;
    let started = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const wait = shown && c.startsWith(shown) ? SETTLE_MS : 0;
    shown = c;
    const stop = watchNear(node, (near) => {
      if (!near || started) return;
      started = true;
      const paint = () => void highlightCode(c, l).then((h) => live && (html = h));
      if (wait) timer = setTimeout(paint, wait);
      else paint();
    });
    return () => {
      live = false;
      clearTimeout(timer);
      stop();
    };
  });

  const copy = () => copyFlash(code, (v) => (copied = v));
</script>

<div class="code" bind:this={el}>
  <div class="bar">
    <span class="lang">{lang}</span>
    <button class="copy" title={t('chat.copy')} aria-label={t('chat.copy')} onclick={copy}>
      {#if copied}<Check size={13} />{:else}<Copy size={13} />{/if}
    </button>
  </div>
  {#if html !== null}
    <pre class="hljs"><code>{@html html}</code></pre>
  {:else}
    <pre><code>{code}</code></pre>
  {/if}
</div>

<style>
  .code {
    margin: 6px 0;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--bg-subtle);
    overflow: hidden;
  }
  .bar {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: 2px 4px 2px 10px;
    border-bottom: 1px solid var(--border);
    font-size: var(--fs-xs);
    color: var(--text-3);
    user-select: none;
    -webkit-user-select: none;
  }
  .copy {
    display: grid;
    place-items: center;
    min-width: 28px;
    min-height: 26px;
    border: 0;
    border-radius: var(--radius);
    background: none;
    color: var(--text-2);
    cursor: pointer;
  }
  .copy:hover {
    background: var(--surface-hover);
  }
  pre {
    margin: 0;
    padding: 8px 10px;
    overflow-x: auto;
    font: 12px/1.5 var(--mono);
    color: var(--text);
  }
  .hljs :global(.hljs-keyword),
  .hljs :global(.hljs-built_in),
  .hljs :global(.hljs-literal) {
    color: var(--hl-keyword);
  }
  .hljs :global(.hljs-string),
  .hljs :global(.hljs-regexp),
  .hljs :global(.hljs-attr) {
    color: var(--hl-string);
  }
  .hljs :global(.hljs-number) {
    color: var(--hl-number);
  }
  .hljs :global(.hljs-comment) {
    color: var(--hl-comment);
    font-style: italic;
  }
  .hljs :global(.hljs-title),
  .hljs :global(.hljs-section) {
    color: var(--hl-title);
  }
  .hljs :global(.hljs-type),
  .hljs :global(.hljs-name),
  .hljs :global(.hljs-tag) {
    color: var(--hl-type);
  }
</style>
