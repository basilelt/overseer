<script lang="ts">
  import ChevronRight from '@lucide/svelte/icons/chevron-right';
  import { t } from '../../i18n.svelte';
  import type { Pastes } from '../../chat/pastes';

  let { paste }: { paste: Pastes[number] } = $props();

  let open = $state(false);
  const first = $derived(paste.text.trimStart().split('\n', 1)[0].slice(0, 200));
</script>

<div>
  <button class="paste" aria-expanded={open} onclick={() => (open = !open)}>
    <span class="chev" class:open><ChevronRight size={13} /></span>
    <span class="first">{first}</span>
    <span class="n faint">{t('chat.pasted', { n: paste.lines })}</span>
  </button>
  {#if open}<pre>{paste.text}{#if paste.truncated}{`\n${t('chat.truncated')}`}{/if}</pre>{/if}
</div>

<style>
  div {
    white-space: normal;
  }
  .paste {
    display: flex;
    align-items: center;
    gap: 6px;
    max-width: 100%;
    min-height: 28px;
    margin: 2px 0;
    padding: 2px 8px 2px 4px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--surface);
    color: var(--text);
    font: inherit;
    font-size: var(--fs-sm);
    text-align: left;
    white-space: nowrap;
    cursor: pointer;
  }
  :global(.phone) .paste {
    min-height: var(--touch);
  }
  .paste:hover {
    background: var(--surface-hover);
  }
  .chev {
    display: grid;
    flex: none;
  }
  .chev.open {
    transform: rotate(90deg);
  }
  .first {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .n {
    flex: none;
  }
  pre {
    max-height: 50vh;
    margin: 2px 0;
    padding: 8px;
    overflow: auto;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--surface);
    font-family: var(--mono);
    font-size: var(--fs-sm);
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    user-select: text;
    -webkit-user-select: text;
  }
</style>
