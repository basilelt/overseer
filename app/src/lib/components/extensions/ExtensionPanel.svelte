<script lang="ts">
  import { onMount } from 'svelte';
  import RefreshCw from '@lucide/svelte/icons/refresh-cw';
  import Modal from '../ui/Modal.svelte';
  import ExtNode from './ExtNode.svelte';
  import { extensionsApi } from '../../extensions/api';
  import { clean, inputsOf, parsePanelKey } from '../../extensions/ext-ui';
  import { extensions } from '../../extensions/extensions.svelte';
  import type { UiNode } from '../../extensions/types';
  import { xt } from '../../extensions/strings';
  import { app } from '../../state.svelte';
  import { errorText } from '../../error-text';

  let { onclose }: { onclose: () => void } = $props();

  const key = parsePanelKey(app.overlayArg);
  const info = $derived(extensions.list.find((e) => e.id === key?.ext));
  const title = $derived(info?.panels?.find((p) => p.id === key?.panel)?.title ?? info?.name ?? xt('title'));

  let ui = $state.raw<UiNode | null>(null);
  let inputs = $state<Record<string, string>>({});
  let error = $state('');
  let busy = $state(false);
  let loaded = $state(false);

  function show(next: UiNode | null | undefined, fresh: boolean) {
    const tree = clean(next);
    const own = inputsOf(tree);
    inputs = fresh ? own : Object.fromEntries(Object.keys(own).map((k) => [k, inputs[k] ?? own[k]]));
    ui = tree;
  }

  async function run(call: () => Promise<{ ui: UiNode | null }>, fresh: boolean) {
    if (!key || busy) return;
    busy = true;
    error = '';
    try {
      const r = await call();
      if (r.ui) show(r.ui, fresh);
    } catch (e) {
      error = errorText(e);
    } finally {
      busy = false;
      loaded = true;
    }
  }

  const render = () => run(() => extensionsApi(app.requireClient()).render(key!.ext, key!.panel), false);
  const act = (action: string, value: unknown) => run(() => extensionsApi(app.requireClient()).action(key!.ext, key!.panel, action, value, { ...inputs }), true);

  onMount(() => {
    if (key) void render();
    else loaded = true;
  });
</script>

<Modal {title} {onclose} width={640}>
  <div class="bar">
    <button class="icon-btn" aria-label={xt('refresh')} title={xt('refresh')} disabled={busy} onclick={render}><RefreshCw size={14} /></button>
  </div>
  {#if error}
    <p class="error" role="alert">{xt('panelFailed', { error })}</p>
  {/if}
  {#if ui}
    <ExtNode node={ui} {inputs} {act} {busy} net={info?.capabilities?.includes('net') ?? false} />
  {:else if loaded && !error}
    <p class="empty">{xt('panelEmpty')}</p>
  {/if}
</Modal>

<style>
  .bar {
    display: flex;
    justify-content: flex-end;
    margin-bottom: 8px;
  }
  .error {
    color: var(--st-failed);
    white-space: pre-wrap;
    user-select: text;
    -webkit-user-select: text;
  }
  .empty {
    color: var(--text-3);
    text-align: center;
    padding: 18px 0;
  }
</style>
