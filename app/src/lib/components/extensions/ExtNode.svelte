<script lang="ts">
  import ExtNode from './ExtNode.svelte';
  import { progressOf, safeUrl, str } from '../../extensions/ext-ui';
  import type { UiNode } from '../../extensions/types';
  import { xt } from '../../extensions/strings';
  import { openExternal } from '../../ports/ports.svelte';

  let { node, inputs, act, busy, net }: { node: UiNode; inputs: Record<string, string>; act: (action: string, value: unknown) => void; busy: boolean; net: boolean } = $props();

  const rows = $derived(Array.isArray(node.rows) ? (node.rows as unknown[][]) : []);
  const columns = $derived(Array.isArray(node.columns) ? (node.columns as unknown[]) : []);
  const items = $derived(Array.isArray(node.items) ? (node.items as unknown[]) : []);
  const name = $derived(str(node.name) || 'input');
  const url = $derived(safeUrl(node.url));
  let asking = $state<string | null>(null);

  function open(to: string) {
    asking = null;
    void openExternal(to);
  }

  function submit(e: KeyboardEvent) {
    if (e.key === 'Enter' && typeof node.action === 'string') act(node.action, inputs[name] ?? '');
  }
</script>

{#if node.type === 'stack' || node.type === 'row'}
  <div class={node.type}>
    {#each node.children ?? [] as child}<ExtNode node={child} {inputs} {act} {busy} {net} />{/each}
  </div>
{:else if node.type === 'heading'}
  <h3>{str(node.text)}</h3>
{:else if node.type === 'text'}
  <p>{str(node.text)}</p>
{:else if node.type === 'code'}
  <pre class="mono">{str(node.text)}</pre>
{:else if node.type === 'badge'}
  <span class="badge">{str(node.text)}</span>
{:else if node.type === 'list'}
  <ul>
    {#each items as item}<li>{str(item)}</li>{/each}
  </ul>
{:else if node.type === 'table'}
  <table>
    <thead><tr>{#each columns as c}<th>{str(c)}</th>{/each}</tr></thead>
    <tbody>
      {#each rows as row}<tr>{#each row as cell}<td>{str(cell)}</td>{/each}</tr>{/each}
    </tbody>
  </table>
{:else if node.type === 'button'}
  <button class="btn" disabled={busy} onclick={() => act(str(node.action), node.value)}>{str(node.label)}</button>
{:else if node.type === 'input'}
  <input class="field" bind:value={inputs[name]} placeholder={str(node.placeholder)} aria-label={str(node.placeholder) || name} onkeydown={submit} spellcheck="false" />
{:else if node.type === 'progress'}
  <div class="progress">
    <progress max="1" value={progressOf(node.value)}></progress>
    {#if node.label}<small>{str(node.label)}</small>{/if}
  </div>
{:else if node.type === 'link'}
  {#if url}
    <div class="link">
      {#if net}
        <a href={url} rel="noopener noreferrer" onclick={(e) => (e.preventDefault(), open(url))}>{str(node.label) || url}</a>
      {:else}
        <button class="linkish" aria-expanded={asking === url} onclick={() => (asking = asking === url ? null : url)}>{str(node.label) || url}</button>
      {/if}
      <small class="mono">{new URL(url).host}</small>
    </div>
    {#if asking === url}
      <div class="ask" role="group" aria-label={xt('linkAsk')}>
        <span>{xt('linkAsk')}</span>
        <span class="mono address">{url}</span>
        <div class="row">
          <button class="btn primary" onclick={() => open(url)}>{xt('linkOpen')}</button>
          <button class="btn" onclick={() => (asking = null)}>{xt('cancel')}</button>
        </div>
      </div>
    {/if}
  {/if}
{/if}

<style>
  .stack {
    display: flex;
    flex-direction: column;
    gap: 8px;
    min-width: 0;
  }
  .row {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 8px;
  }
  h3 {
    margin: 0;
    font-size: var(--fs-md);
    font-weight: 600;
  }
  p {
    margin: 0;
    color: var(--text-2);
    white-space: pre-wrap;
    user-select: text;
    -webkit-user-select: text;
  }
  pre {
    margin: 0;
    padding: 8px;
    background: var(--surface-2);
    border-radius: var(--radius);
    overflow: auto;
    font-size: var(--fs-sm);
    user-select: text;
    -webkit-user-select: text;
  }
  .badge {
    padding: 1px 8px;
    border-radius: var(--radius-pill);
    background: var(--surface-2);
    color: var(--text-2);
    font-size: var(--fs-sm);
  }
  ul {
    margin: 0;
    padding-left: 18px;
    color: var(--text-2);
  }
  table {
    width: 100%;
    border-collapse: collapse;
    font-size: var(--fs-sm);
  }
  th {
    text-align: left;
    font-weight: 500;
    font-size: var(--fs-sm);
    color: var(--text-3);
    padding: 0 8px 6px;
    border-bottom: 1px solid var(--border);
  }
  td {
    padding: 4px 8px;
    border-bottom: 1px solid var(--border);
    user-select: text;
    -webkit-user-select: text;
  }
  .field {
    height: 28px;
    flex: 1 1 160px;
    min-width: 0;
    color: var(--text);
  }
  .progress {
    display: grid;
    gap: 4px;
  }
  progress {
    width: 100%;
    accent-color: var(--accent);
  }
  small {
    color: var(--text-3);
    font-size: var(--fs-sm);
  }
  a,
  .linkish {
    color: var(--accent);
    overflow-wrap: anywhere;
  }
  .linkish {
    padding: 0;
    border: 0;
    background: none;
    font: inherit;
    text-align: start;
    text-decoration: underline;
    cursor: pointer;
  }
  .link {
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    gap: 8px;
    min-width: 0;
  }
  .link small {
    overflow-wrap: anywhere;
  }
  .ask {
    display: grid;
    gap: 8px;
    padding: 8px 12px;
    border-radius: var(--radius);
    background: var(--surface-2);
    font-size: var(--fs-sm);
  }
  .address {
    max-height: 160px;
    overflow: auto;
    overflow-wrap: anywhere;
    user-select: text;
    -webkit-user-select: text;
  }
</style>
