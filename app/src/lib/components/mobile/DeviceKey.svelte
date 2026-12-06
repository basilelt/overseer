<script lang="ts">
  import { onMount, untrack } from 'svelte';
  import Copy from '@lucide/svelte/icons/copy';
  import TriangleAlert from '@lucide/svelte/icons/triangle-alert';
  import { t } from '../../i18n.svelte';
  import { app } from '../../state.svelte';
  import { DISCOURAGED_KIND, DeviceKeyModel, KEY_KINDS, RECOMMENDED_KIND, kindLabel } from '../../mobile/device-key.svelte';

  let { model }: { model?: DeviceKeyModel } = $props();
  const m = untrack(() => model) ?? new DeviceKeyModel(() => app.client);

  onMount(() => void (untrack(() => model) ? null : m.load()));

  async function copy(text: string) {
    try {
      await app.client?.copyText(text);
      app.notify(t('mobile.key.copied'));
    } catch (e) {
      app.notify(t('mobile.key.copyFailed', { error: String((e as Error)?.message ?? e) }), 'error');
    }
  }
</script>

<div class="key">
  <p class="intro">{t('mobile.key.intro')}</p>
  {#if m.error && !m.key}
    <p class="error" role="alert">{m.error}</p>
  {:else if !m.key}
    <p class="faint">{t('mobile.key.loading')}</p>
  {:else}
    <span class="label">{t('mobile.key.type')}</span>
    <strong class="kind">{kindLabel(m.key.kind)}</strong>
    {#if m.key.weak}
      <div class="warn" role="note">
        <span class="icon"><TriangleAlert size={16} /></span>
        <div>
          <strong>{t('mobile.key.weakTitle')}</strong>
          <p>{t('mobile.key.weakBody', { type: kindLabel(m.key.kind) })}</p>
        </div>
      </div>
    {/if}
    <span class="label">{t('mobile.key.public')}</span>
    <code class="mono public">{m.key.publicKey}</code>
    <span class="label">{t('mobile.key.fingerprint')}</span>
    <code class="mono">{m.key.fingerprint}</code>
    <div class="actions">
      <button class="btn primary" onclick={() => copy(m.key!.installCommand)}><Copy size={15} />{t('mobile.key.copyCommand')}</button>
      <button class="btn" onclick={() => copy(m.key!.publicKey)}><Copy size={15} />{t('mobile.key.copyPublic')}</button>
    </div>
    <h3>{t('mobile.key.howTitle')}</h3>
    <ol>
      <li>{t('mobile.key.how1')}</li>
      <li>{t('mobile.key.how2')}</li>
      <li>{t('mobile.key.how3')}</li>
    </ol>

    {#if m.key.previous}
      <h3>{t('mobile.key.previousTitle')}</h3>
      <p class="note">{t('mobile.key.previousBody')}</p>
      <span class="label">{kindLabel(m.key.previous.kind)} · {t('mobile.key.fingerprint')}</span>
      <code class="mono">{m.key.previous.fingerprint}</code>
      <div class="actions">
        <button class="btn" disabled={m.busy} onclick={() => m.forgetPrevious()}>{t('mobile.key.forgetPrevious')}</button>
      </div>
    {/if}

    <h3>{t('mobile.key.newTitle')}</h3>
    {#if !m.open}
      <div class="actions">
        <button class="btn" onclick={() => m.start()}>{t('mobile.key.newButton')}</button>
      </div>
    {:else}
      <p class="note">{t('mobile.key.newIntro')}</p>
      <div class="kinds" role="radiogroup" aria-label={t('mobile.key.type')}>
        {#each KEY_KINDS as k (k)}
          <label class="kind-row" class:on={m.kind === k}>
            <input type="radio" name="device-key-kind" value={k} checked={m.kind === k} disabled={m.busy} onchange={() => m.pick(k)} />
            <span class="name">{t(`mobile.key.kind.${k}`)}</span>
            {#if k === RECOMMENDED_KIND}<span class="tag good">{t('mobile.key.recommended')}</span>{/if}
            {#if k === DISCOURAGED_KIND}<span class="tag bad">{t('mobile.key.notRecommended')}</span>{/if}
          </label>
        {/each}
      </div>
      <p class="note">{t('mobile.key.newHow')}</p>
      {#if m.busy}<p class="faint" role="status">{t('mobile.key.generating')}</p>{/if}
      {#if m.error}<p class="error" role="alert">{m.error}</p>{/if}
      <div class="actions">
        <button class="btn primary" disabled={m.busy} onclick={() => m.generate()}>
          {m.armed ? t('mobile.key.generateConfirm', { type: kindLabel(m.kind) }) : t('mobile.key.generate')}
        </button>
        <button class="btn" disabled={m.busy} onclick={() => m.cancel()}>{t('mobile.key.cancel')}</button>
      </div>
    {/if}
    {#if m.error && !m.open}<p class="error" role="alert">{m.error}</p>{/if}
  {/if}
</div>

<style>
  .key {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  .intro {
    margin: 0 0 8px;
    color: var(--text-2);
    line-height: 1.5;
  }
  .label {
    margin-top: 6px;
    font-size: 12px;
    color: var(--text-3);
  }
  .kind {
    font-size: 14px;
    font-weight: 600;
  }
  .warn {
    display: flex;
    gap: 10px;
    padding: 12px;
    border: 1px solid var(--border);
    border-left: 2px solid var(--st-paused);
    border-radius: var(--radius);
    background: var(--bg-subtle);
    color: var(--st-paused);
  }
  .icon {
    flex: none;
    margin-top: 2px;
  }
  .warn strong {
    color: var(--text);
    font-weight: 600;
  }
  .warn p {
    margin: 4px 0 0;
    color: var(--text-2);
    line-height: 1.5;
  }
  code {
    display: block;
    padding: 10px 12px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--bg-subtle);
    color: var(--text);
    font-size: 12px;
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
    gap: 8px;
  }
  h3 {
    margin: 18px 0 0;
    font-size: 13px;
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
  .note {
    margin: 0;
    color: var(--text-2);
    line-height: 1.5;
  }
  .kinds {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .kind-row {
    display: flex;
    align-items: center;
    gap: 10px;
    min-height: 44px;
    padding: 0 12px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--bg-subtle);
  }
  .kind-row.on {
    border-color: var(--accent);
    background: var(--accent-soft);
  }
  .kind-row input {
    margin: 0;
    accent-color: var(--accent);
  }
  .name {
    flex: 1;
  }
  .tag {
    font-size: 12px;
  }
  .tag.good {
    color: var(--st-input);
  }
  .tag.bad {
    color: var(--st-failed);
  }
  .error {
    margin: 0;
    color: var(--st-failed);
  }
</style>
