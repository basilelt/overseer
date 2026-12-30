<script lang="ts">
  import '../../i18n/parts/mobile.use';
  import { onMount, untrack } from 'svelte';
  import Copy from '@lucide/svelte/icons/copy';
  import TriangleAlert from '@lucide/svelte/icons/triangle-alert';
  import { t } from '../../i18n.svelte';
  import { app } from '../../state.svelte';
  import { DISCOURAGED_KIND, DeviceKeyModel, KEY_KINDS, RECOMMENDED_KIND, COLLAPSE_OVER, isMldsa, kindLabel, shortKey } from '../../mobile/device-key.svelte';
  import { errorText } from '../../error-text';

  let { model }: { model?: DeviceKeyModel } = $props();
  const m = untrack(() => model) ?? new DeviceKeyModel(() => app.client);

  onMount(() => void (untrack(() => model) ? null : m.load()));

  async function copy(text: string) {
    try {
      await app.client?.copyText(text);
      app.notify(t('mobile.key.copied'));
    } catch (e) {
      app.notify(t('mobile.key.copyFailed', { error: errorText(e) }), 'error');
    }
  }
</script>

{#snippet forget()}
  {#if m.forgetArmed}
    <p class="note">{m.pending().length ? t('mobile.key.forgetPending', { hosts: m.pending().map((h) => h.label || h.host).join(', ') }) : t('mobile.key.forgetConfirm')}</p>
  {/if}
  <div class="actions">
    <button class="btn" disabled={m.busy} onclick={() => m.forgetPrevious()}>{m.forgetArmed ? t('mobile.key.forgetConfirm') : t('mobile.key.forgetPrevious')}</button>
  </div>
{/snippet}

<div class="key">
  <p class="intro">{t('mobile.key.intro')}</p>
  {#if m.error && !m.key}
    <p class="error" role="alert">{m.error}</p>
    <p class="note">{t('mobile.key.unreadable')}</p>
    <div class="actions">
      <button class="btn primary" onclick={() => m.load()}>{t('common.retry')}</button>
      <button class="btn" onclick={() => m.generate()}>{m.armed ? t('mobile.key.generateConfirm', { type: kindLabel(m.kind) }) : t('mobile.key.newButton')}</button>
    </div>
  {:else if !m.key}
    <p class="faint">{t('mobile.key.loading')}</p>
  {:else}
    <span class="label">{t('mobile.key.type')}</span>
    {#each m.shown as k, i (k.fingerprint + k.kind)}
      <div class="keycard" class:secondary={isMldsa(k.kind) && i > 0}>
        <strong class="kind">{kindLabel(k.kind)}</strong>
        {#if isMldsa(k.kind) && i > 0}<p class="note">{t('mobile.key.mldsaTitle')}</p>{/if}
        {#if k === m.key.keys[0] && m.key.weak}
          <div class="warn" role="note">
            <span class="icon"><TriangleAlert size={16} /></span>
            <div>
              <strong>{t('mobile.key.weakTitle')}</strong>
              <p>{t('mobile.key.weakBody', { type: kindLabel(k.kind) })}</p>
            </div>
          </div>
        {/if}
        <code class="mono public">{m.expanded ? k.publicKey : shortKey(k.publicKey)}</code>
        <code class="mono">{k.fingerprint}</code>
      </div>
    {/each}
    {#if m.key.keys.some((k) => k.publicKey.length > COLLAPSE_OVER)}
      <button class="btn link" onclick={() => (m.expanded = !m.expanded)} aria-expanded={m.expanded}>{m.expanded ? t('mobile.key.collapse') : t('mobile.key.expand')}</button>
    {/if}
    <div class="actions">
      <button class="btn primary" onclick={() => copy(m.key!.installCommand)}><Copy size={15} />{t('mobile.key.copyCommand')}</button>
      <button class="btn" onclick={() => copy(m.shown.map((k) => k.publicKey).join('\n'))}><Copy size={15} />{t('mobile.key.copyPublic')}</button>
    </div>
    <h3>{t('mobile.key.howTitle')}</h3>
    <ol>
      <li>{t('mobile.key.how1')}</li>
      <li>{t('mobile.key.how2')}</li>
      <li>{t('mobile.key.how3')}</li>
    </ol>

    {#if m.key.previousError}
      <div class="warn" role="alert">
        <span class="icon"><TriangleAlert size={16} /></span>
        <div>
          <strong>{t('mobile.key.previousUnreadable')}</strong>
          <p>{t('mobile.key.previousUnreadableBody')}</p>
          <p>{m.key.previousError}</p>
        </div>
      </div>
      {#if !m.key.previous.length}{@render forget()}{/if}
    {/if}

    {#if m.key.previous.length}
      <h3>{t('mobile.key.previousTitle')}</h3>
      <p class="note">{t('mobile.key.previousBody')}</p>
      {#each m.key.previous as p (p.fingerprint + p.kind)}
        <span class="label">{kindLabel(p.kind)} · {t('mobile.key.fingerprint')}</span>
        <code class="mono">{p.fingerprint}</code>
      {/each}

      <h3>{t('mobile.key.serversTitle')}</h3>
      {#if !m.hosts.length}
        <p class="note">{t('mobile.key.serversEmpty')}</p>
      {:else}
        <p class="note">{t('mobile.key.serversHint')}</p>
        <ul class="servers">
          {#each m.hosts as h (h.id)}
            {@const status = m.hostStatus(h.id)}
            {@const st = m.hostState(h.id)}
            <li class="server">
              <div class="head">
                <span class="name">{h.label || h.host}</span>
                <span class="status" class:ok={status === 'sent' || status === 'removed'} role="status">
                  {#if status === 'idle'}{t('mobile.key.st.idle')}
                  {:else if status === 'sending'}{t('mobile.key.st.sending')}
                  {:else if status === 'removing'}{t('mobile.key.st.removing')}
                  {:else if status === 'removed'}{t('mobile.key.st.removed')}
                  {:else if m.fallbackOnly(h.id)}{t('mobile.key.st.fallback')}
                  {:else if isMldsa(m.key.keys[0].kind) && st.accepted.some(isMldsa)}{t('mobile.key.st.mldsa')}
                  {:else}{t('mobile.key.st.sent')}{/if}
                </span>
              </div>
              {#if m.hostErrors[h.id]}<p class="error" role="alert">{m.hostErrors[h.id]}</p>{/if}
              {#if status !== 'removed'}
                <div class="row-actions">
                  <button class="btn" disabled={!!m.working[h.id]} onclick={() => m.send(h.id)}>{st.sent ? t('mobile.key.sendAgain') : t('mobile.key.sendNew')}</button>
                  {#if st.sent}<button class="btn" disabled={!!m.working[h.id]} onclick={() => m.removeOld(h.id)}>{t('mobile.key.removeOld')}</button>{/if}
                </div>
              {/if}
            </li>
          {/each}
        </ul>
        <div class="actions">
          <button class="btn" disabled={Object.keys(m.working).length > 0} onclick={() => m.sendAll()}>{t('mobile.key.sendAll')}</button>
        </div>
      {/if}
      {@render forget()}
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
          {#if k === RECOMMENDED_KIND}<p class="sub">{t('mobile.key.mldsaNote')}</p>{/if}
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
    font-size: var(--fs-sm);
    color: var(--text-3);
  }
  .kind {
    font-size: var(--fs-lg);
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
    height: auto;
    padding-block: 8px;
    white-space: normal;
    justify-content: center;
    gap: 8px;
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
  .sub {
    margin: -2px 0 4px 12px;
    font-size: var(--fs-sm);
    color: var(--text-3);
    line-height: 1.4;
  }
  .keycard {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .keycard.secondary {
    margin-top: 6px;
  }
  .btn.link {
    align-self: flex-start;
    min-height: 44px;
  }
  .servers {
    display: flex;
    flex-direction: column;
    gap: 8px;
    margin: 0;
    padding: 0;
    list-style: none;
  }
  .server {
    padding: 12px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--bg-subtle);
  }
  .head {
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .head .name {
    font-weight: 600;
  }
  .status {
    font-size: var(--fs-sm);
    color: var(--text-3);
  }
  .status.ok {
    color: var(--st-input-ink);
  }
  .row-actions {
    display: flex;
    gap: 8px;
    margin-top: 10px;
  }
  .row-actions .btn {
    flex: 1;
    min-height: 44px;
    justify-content: center;
  }
  .tag {
    font-size: var(--fs-sm);
  }
  .tag.good {
    color: var(--st-input-ink);
  }
  .tag.bad {
    color: var(--st-failed);
  }
  .error {
    margin: 0;
    color: var(--st-failed);
  }
</style>
