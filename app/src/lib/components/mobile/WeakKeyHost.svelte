<script lang="ts">
  import '../../i18n/parts/mobile.use';
  import Modal from '../ui/Modal.svelte';
  import { t } from '../../i18n.svelte';
  import { kindLabel } from '../../mobile/device-key.svelte';
  import { weakKey } from '../../mobile/weak-key.svelte';

  $effect(() => weakKey.sync());
</script>

{#if weakKey.open}
  <Modal closeOnEscape title={t('mobile.weakKey.title')} onclose={() => weakKey.snooze()} width={380}>
    <p class="body">{t('mobile.weakKey.body', { type: kindLabel(weakKey.kind) })}</p>
    {#snippet footer()}
      <button class="btn ghost" onclick={() => weakKey.snooze()}>{t('mobile.weakKey.later')}</button>
      <button class="btn primary" onclick={() => weakKey.change()}>{t('mobile.weakKey.change')}</button>
    {/snippet}
  </Modal>
{/if}

<style>
  .body {
    margin: 0;
    color: var(--text-2);
    line-height: 1.5;
  }
</style>
