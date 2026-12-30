<script lang="ts">
  import '../../i18n/parts/mobile.use';
  import '../../i18n/parts/webssh.use';
  import { onMount } from 'svelte';
  import Copy from '@lucide/svelte/icons/copy';
  import { t, type Key } from '../../i18n.svelte';
  import { app } from '../../state.svelte';
  import { keyImportReason } from '../../web/key-errors';
  import { shortKey } from '../../mobile/device-key.svelte';
  import type { DeviceKey } from '../../types';

  let key = $state<DeviceKey | null>(null);
  let error = $state<string | null>(null);
  let armed = $state(false);
  let importing = $state(false);
  let pem = $state('');
  let expanded = $state(false);

  onMount(() => void load(() => app.client?.deviceKey()));

  async function load(run: () => Promise<DeviceKey | undefined> | undefined) {
    error = null;
    try {
      key = (await run()) ?? key;
    } catch (e) {
      const reason = keyImportReason(e);
      error = reason ? t(`webssh.key.err.${reason}` as Key) : String((e as Error)?.message ?? e);
    }
  }

  async function copy(text: string) {
    try {
      await app.client?.copyText(text);
      app.notify(t('mobile.key.copied'));
    } catch (e) {
      app.notify(t('mobile.key.copyFailed', { error: String((e as Error)?.message ?? e) }), 'error');
    }
  }

  async function renew() {
    if (!armed) {
      armed = true;
      return;
    }
    armed = false;
    await load(() => app.client?.newDeviceKey('ed25519'));
  }

  async function doImport() {
    await load(() => app.client?.importDeviceKey?.(pem));
    if (!error) {
      pem = '';
      importing = false;
    }
  }
</script>

<div class="key">
  <p class="intro">{t('webssh.key.intro')}</p>
  {#if error && !importing}<p class="error" role="alert">{error}</p>{/if}
  {#if key}
    <span class="label">{t('mobile.key.fingerprint')}</span>
    <code class="mono">{key.fingerprint}</code>
    <code class="mono public">{expanded ? key.publicKey : shortKey(key.publicKey)}</code>
    <button class="btn link" onclick={() => (expanded = !expanded)} aria-expanded={expanded}>{expanded ? t('mobile.key.collapse') : t('mobile.key.expand')}</button>
    <div class="actions">
      <button class="btn primary" onclick={() => copy(key!.installCommand)}><Copy size={15} />{t('mobile.key.copyCommand')}</button>
      <button class="btn" onclick={() => copy(key!.publicKey)}><Copy size={15} />{t('mobile.key.copyPublic')}</button>
    </div>
    <h3>{t('mobile.key.howTitle')}</h3>
    <ol>
      <li>{t('webssh.key.how1')}</li>
      <li>{t('mobile.key.how2')}</li>
    </ol>
  {:else if !error}
    <p class="faint">{t('mobile.key.loading')}</p>
  {/if}
  <h3>{t('mobile.key.newTitle')}</h3>
  <div class="actions">
    <button class="btn" onclick={renew}>{armed ? t('webssh.key.newConfirm') : t('webssh.key.new')}</button>
    <button class="btn" onclick={() => (importing = !importing)} aria-expanded={importing}>{t('webssh.key.import')}</button>
  </div>
  {#if importing}
    <p class="note">{t('webssh.key.importHint')}</p>
    {#if error}<p class="error" role="alert">{error}</p>{/if}
    <textarea bind:value={pem} rows="6" spellcheck="false" autocapitalize="off" autocomplete="off" aria-label={t('webssh.key.import')}></textarea>
    <div class="actions">
      <button class="btn primary" disabled={!pem.trim()} onclick={doImport}>{t('webssh.key.importDo')}</button>
    </div>
  {/if}
</div>

<style>
  .key {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  .intro,
  .note {
    margin: 0 0 8px;
    color: var(--text-2);
    line-height: 1.5;
  }
  .label {
    margin-top: 6px;
    font-size: var(--fs-sm);
    color: var(--text-3);
  }
  code {
    display: block;
    padding: 10px 12px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--bg-subtle);
    color: var(--text);
    font-size: var(--fs-sm);
    word-break: break-all;
    user-select: text;
    -webkit-user-select: text;
  }
  .public {
    line-height: 1.5;
  }
  .actions {
    display: flex;
    flex-direction: column;
    gap: 8px;
    margin-top: 12px;
  }
  .actions .btn {
    min-height: 44px;
    justify-content: center;
    height: auto;
    white-space: normal;
    text-align: center;
    padding-block: 8px;
    gap: 8px;
  }
  .btn.link {
    align-self: flex-start;
    min-height: 44px;
  }
  h3 {
    margin: 18px 0 0;
    font-size: var(--fs-md);
    font-weight: 600;
  }
  ol {
    margin: 0;
    padding-left: 20px;
    color: var(--text-2);
    line-height: 1.5;
  }
  li + li {
    margin-top: 6px;
  }
  textarea {
    width: 100%;
    box-sizing: border-box;
    padding: 10px 12px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--bg-subtle);
    color: var(--text);
    font-family: var(--font-mono, monospace);
    font-size: var(--fs-sm);
  }
  .error {
    margin: 0;
    color: var(--st-failed);
  }
</style>
