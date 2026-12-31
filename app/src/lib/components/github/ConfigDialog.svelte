<script lang="ts">
  import ExternalLink from '@lucide/svelte/icons/external-link';
  import { app } from '../../state.svelte';
  import { ghError } from '../../github/format';
  import { review } from '../../github/ask.svelte';
  import { startReview } from '../../github/open.svelte';
  import { gt } from '../../github/strings';
  import type { ConfigAsk } from '../../github/types';
  import { openExternal } from '../../ports/ports.svelte';
  import Modal from '../ui/Modal.svelte';

  let { ask }: { ask: ConfigAsk } = $props();

  const close = () => review.done(ask);

  function onkeydown(e: KeyboardEvent) {
    if (e.key !== 'Escape') return;
    e.preventDefault();
    e.stopImmediatePropagation();
    close();
  }

  async function start() {
    const { pr, accept, autoApprove } = ask;
    close();
    try {
      await startReview(pr, { acceptConfig: accept, ...(autoApprove ? { autoApprove } : {}) });
    } catch (e) {
      app.notify(gt('startFailed', { error: ghError(e).message }), 'error');
    }
  }
</script>

<svelte:window onkeydowncapture={onkeydown} />

<Modal title={gt(ask.partial || ask.runsProject ? 'configPartialTitle' : 'configTitle')} onclose={close} width={520}>
  <p class="muted">{gt(ask.runsProject ? 'configProject' : ask.partial ? 'configPartial' : 'configBody', { n: ask.pr.number })}{ask.runsProject && ask.partial ? ` ${gt('configRest')}` : ''}</p>
  <ul class="mono">
    {#each ask.files as f (f)}<li>{f}</li>{/each}
  </ul>
  <button class="btn ghost" onclick={() => void openExternal(`${ask.pr.url}/files`)}><ExternalLink size={14} />{gt('configDiff')}</button>
  {#snippet footer()}
    <span class="spacer"></span>
    <button class="btn" onclick={close}>{gt('configCancel')}</button>
    <button class="btn primary" onclick={(e) => e.detail < 2 && start()}>{gt('configStart')}</button>
  {/snippet}
</Modal>

<style>
  p {
    margin: 0;
  }
  ul {
    list-style: none;
    margin: 12px 0;
    padding: 8px 12px;
    max-height: 40vh;
    overflow-y: auto;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--bg-subtle);
    font-size: var(--fs-sm);
  }
  li {
    padding: 2px 0;
    overflow-wrap: anywhere;
  }
</style>
