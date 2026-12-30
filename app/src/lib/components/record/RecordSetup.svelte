<script lang="ts">
  import Circle from '@lucide/svelte/icons/circle';
  import { onMount } from 'svelte';
  import Modal from '../ui/Modal.svelte';
  import { app } from '../../state.svelte';
  import { feedback } from '../../feedback/feedback.svelte';
  import { canVideo, MAX_MS } from '../../record/record';
  import { recorder, rt } from '../../record/record.svelte';
  import { errorText } from '../../error-text';

  const supported = canVideo();
  const min = MAX_MS / 60_000;
  let video = $state(supported);

  function start() {
    const wantVideo = supported && video;
    recorder
      .start({ video: wantVideo, onDone: (recording) => feedback.show({ kind: 'bug', recording }) })
      .then((withVideo) => {
        if (wantVideo && !withVideo) app.notify(rt('noVideo'));
      })
      .catch((e) => app.notify(rt('denied', { error: errorText(e) }), 'error'));
  }

  const close = () => recorder.dismiss();

  onMount(() => feedback.close());
</script>

<svelte:window onkeydown={(e) => e.key === 'Escape' && close()} />

<Modal title={rt('setupTitle')} onclose={close} width={460}>
  <div class="setup">
    <p class="small">{rt('setupBody')}</p>
    {#if supported}
      <label class="check">
        <input type="checkbox" class="switch" bind:checked={video} />
        <span>{rt('video')}<small>{rt('videoHint')}</small></span>
      </label>
    {:else}
      <p class="faint small">{rt('noVideo')}</p>
    {/if}
    <p class="faint small">{rt('limit', { min })}</p>
  </div>
  {#snippet footer()}
    <span class="spacer"></span>
    <button class="btn" onclick={close}>{rt('cancel')}</button>
    <button class="btn primary" onclick={start} disabled={recorder.phase === 'starting'}><Circle size={12} fill="currentColor" />{rt('start')}</button>
  {/snippet}
</Modal>

<style>
  .setup {
    display: grid;
    gap: 12px;
  }
  .small {
    font-size: var(--fs-sm);
    margin: 0;
  }
  .faint.small {
    font-size: var(--fs-sm);
  }
  .check {
    display: flex;
    align-items: flex-start;
    gap: 10px;
    font-size: var(--fs-sm);
  }
  .check span {
    display: grid;
  }
  .check small {
    color: var(--text-3);
    font-size: var(--fs-sm);
  }
  .spacer {
    flex: 1;
  }
</style>
