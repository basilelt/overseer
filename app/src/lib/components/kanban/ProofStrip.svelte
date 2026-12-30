<script lang="ts">
  import Copy from '@lucide/svelte/icons/copy';
  import Film from '@lucide/svelte/icons/film';
  import TriangleAlert from '@lucide/svelte/icons/triangle-alert';
  import Trash2 from '@lucide/svelte/icons/trash-2';
  import X from '@lucide/svelte/icons/x';
  import { onDestroy } from 'svelte';
  import { app } from '../../state.svelte';
  import { holdPopup } from '../../popup.svelte';
  import { onBack } from '../../mobile/back';
  import { t } from '../../i18n.svelte';
  import '../../i18n/parts/proof.use';
  import { dataUrl, loadProofFile, seen } from '../../proof/proof';
  import { armedConfirm } from '../../armed-confirm.svelte';
  import Image from '@lucide/svelte/icons/image';
  import type { Proof, ProofFile } from '../../types';
  import { errorText } from '../../error-text';

  let { taskId }: { taskId: string } = $props();

  const base = (id: string) => `/v1/tasks/${encodeURIComponent(id)}/proofs`;
  const call = <T,>(method: string, path: string) => app.requireClient().request<T>(method, path);

  let proofs = $state<Proof[]>([]);
  let markdown = $state('');
  let privateRepo = $state(false);
  let thumbs = $state<Record<string, ProofFile | 'failed' | 'none'>>({});
  let files = $state<Record<string, ProofFile | 'failed' | 'none'>>({});
  let open = $state<Proof | null>(null);
  let busy = $state(false);
  let epoch = 0;

  async function load() {
    const mine = ++epoch;
    try {
      const got = await call<{ proofs: Proof[]; markdown: string; privateRepo?: boolean }>('GET', base(taskId));
      if (mine !== epoch) return;
      proofs = got.proofs;
      markdown = got.markdown;
      privateRepo = got.privateRepo === true;
      if (open && !got.proofs.some((p) => p.id === open?.id)) open = null;
    } catch (e) {
      if (mine === epoch && (e as { status?: number })?.status !== 404) app.notify(errorText(e), 'error');
    }
  }

  const pending = new Map<string, Promise<void>>();

  function fetchFile(p: Proof, thumb: boolean, retry = false): Promise<void> {
    const store = thumb ? thumbs : files;
    const key = `${thumb ? 't' : 'f'}${p.id}`;
    if (retry && store[p.id] === 'failed') delete store[p.id];
    if (store[p.id]) return Promise.resolve();
    const running = pending.get(key);
    if (running) return running;
    const mine = taskId;
    const job = (async () => {
      const got = await loadProofFile(call, base(mine), p, thumb);
      if (mine === taskId) store[p.id] = got;
    })().finally(() => pending.get(key) === job && pending.delete(key));
    pending.set(key, job);
    return job;
  }

  $effect(() => {
    taskId;
    proofs = [];
    thumbs = {};
    files = {};
    open = null;
    pending.clear();
    void load();
  });

  const off = app.onChange((_, __, e) => {
    if (e.type === 'task.updated' && (e.data?.task?.id ?? e.data?.id) === taskId) void load();
  });
  onDestroy(off);

  async function copy() {
    try {
      await navigator.clipboard.writeText(markdown);
      app.notify(t('proofs.copied'));
    } catch (e) {
      app.notify(errorText(e), 'error');
    }
  }

  const armed = armedConfirm();
  onDestroy(armed.reset);

  async function remove(p: Proof) {
    if (busy || !armed.press()) return;
    busy = true;
    try {
      await call('DELETE', `${base(taskId)}/${encodeURIComponent(p.id)}`);
      open = null;
      await load();
    } catch (e) {
      app.notify(errorText(e), 'error');
    } finally {
      busy = false;
    }
  }

  function show(p: Proof) {
    armed.reset();
    open = p;
    void fetchFile(p, false, true);
  }

  function onKey(e: KeyboardEvent) {
    if (e.key !== 'Escape' || !open) return;
    e.stopPropagation();
    e.preventDefault();
    open = null;
  }

  $effect(() => (open ? holdPopup() : undefined));
  $effect(() => (open ? onBack(() => (open = null)) : undefined));

  const cur = $derived(open ? files[open.id] : undefined);
</script>

<svelte:window onkeydowncapture={onKey} />

{#if proofs.length}
  <section class="proof" data-tour="visual-proof" aria-label={t('proofs.title')}>
    <div class="top">
      <h4>{t('proofs.title')} · {proofs.length}</h4>
      <button class="btn ghost small" onclick={copy}><Copy size={12} />{t('proofs.copy')}</button>
    </div>
    {#if privateRepo}
      <p class="warn" role="status"><TriangleAlert size={12} />{t('proofs.privateRepo')}</p>
    {/if}
    <div class="row">
      {#each proofs as p (p.id)}
        {@const f = thumbs[p.id]}
        <button class="thumb" title={p.name} aria-label={t('proofs.open', { name: p.name })} onclick={() => show(p)} use:seen={() => p.kind === 'image' && fetchFile(p, true)}>
          {#if p.kind === 'video'}
            <Film size={20} />
          {:else if f && f !== 'failed' && f !== 'none'}
            <img src={dataUrl(f)} alt={p.name} decoding="async" />
          {:else if f === 'none'}
            <span class="faint"><Image size={18} /></span>
          {:else if f === 'failed'}
            <span class="faint"><TriangleAlert size={14} /></span>
          {/if}
          <span class="cap">{p.name}</span>
        </button>
      {/each}
    </div>
  </section>
{/if}

{#if open}
  {@const p = open}
  <div class="veil" role="presentation" onmousedown={(e) => e.target === e.currentTarget && (open = null)}>
    <div class="light" role="dialog" aria-modal="true" aria-label={p.name}>
      <header>
        <div class="who">
          <strong>{p.name}</strong>
          <span class="faint">{new Date(p.createdAt).toLocaleString(undefined, { dateStyle: 'medium', timeStyle: 'short' })}{p.commit ? ` · ${p.commit}` : ''}</span>
        </div>
        <button class="btn danger small" disabled={busy} onclick={() => remove(p)}><Trash2 size={12} />{t(armed.armed ? 'proofs.deleteConfirm' : 'proofs.delete')}</button>
        <button class="icon-btn" aria-label={t('common.close')} onclick={() => (open = null)}><X size={16} /></button>
      </header>
      <div class="media">
        {#if cur === undefined}
          <span class="faint">{t('common.loading')}</span>
        {:else if cur === 'failed' || cur === 'none'}
          <span class="faint">{t('proofs.loadFailed')}</span>
        {:else if cur && cur.kind === 'video'}
          <!-- svelte-ignore a11y_media_has_caption -->
          <video src={dataUrl(cur)} controls preload="metadata"></video>
        {:else if cur}
          <img src={dataUrl(cur)} alt={p.name} />
        {/if}
      </div>
      <footer>
        {#if p.note}<p>{p.note}</p>{/if}
        {#if p.url}<span class="faint">{t('proofs.fromUrl', { url: p.url })}</span>{/if}
      </footer>
    </div>
  </div>
{/if}

<style>
  .proof {
    flex: none;
    margin-bottom: 10px;
  }
  .top {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    margin-bottom: 6px;
  }
  h4 {
    margin: 0;
    font-size: var(--fs-sm);
    font-weight: 500;
    color: var(--text-2);
  }
  .warn {
    display: flex;
    align-items: flex-start;
    gap: 6px;
    margin: 0 0 6px;
    font-size: var(--fs-sm);
    color: var(--attention-ink);
  }
  .small {
    height: 24px;
    font-size: var(--fs-sm);
  }
  .row {
    display: flex;
    gap: 8px;
    overflow-x: auto;
    padding-bottom: 2px;
  }
  .thumb {
    flex: none;
    position: relative;
    width: 120px;
    height: 76px;
    display: flex;
    align-items: center;
    justify-content: center;
    padding: 0;
    overflow: hidden;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--surface-2);
    color: var(--text-2);
    cursor: pointer;
  }
  .thumb:hover,
  .thumb:focus-visible {
    border-color: var(--accent);
  }
  .thumb img {
    position: absolute;
    inset: 0;
    width: 100%;
    height: 100%;
    object-fit: cover;
  }
  .cap {
    position: absolute;
    left: 0;
    right: 0;
    bottom: 0;
    padding: 2px 6px;
    font-size: var(--fs-sm);
    text-align: left;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
    color: var(--text);
    background: color-mix(in srgb, var(--surface) 88%, transparent);
  }
  .veil {
    position: fixed;
    inset: 0;
    z-index: var(--z-picker);
    display: flex;
    align-items: center;
    justify-content: center;
    padding: 24px;
    background: color-mix(in srgb, var(--black) 72%, transparent);
  }
  :global(.phone) .veil {
    padding: 8px;
  }
  .light {
    display: flex;
    flex-direction: column;
    gap: 8px;
    max-width: min(1100px, 100%);
    max-height: 100%;
    padding: 12px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--surface);
  }
  header {
    display: flex;
    align-items: center;
    gap: 8px;
  }
  .who {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    font-size: var(--fs-md);
  }
  .who strong {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .media {
    min-height: 0;
    display: flex;
    align-items: center;
    justify-content: center;
    overflow: auto;
  }
  .media img,
  .media video {
    max-width: 100%;
    max-height: 70vh;
    object-fit: contain;
  }
  footer {
    display: flex;
    flex-direction: column;
    gap: 4px;
    font-size: var(--fs-sm);
    user-select: text;
    -webkit-user-select: text;
  }
  footer p {
    margin: 0;
    overflow-wrap: anywhere;
  }
  footer span {
    overflow-wrap: anywhere;
  }
</style>
