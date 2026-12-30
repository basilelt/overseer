<script lang="ts">
  import Mic from '@lucide/svelte/icons/mic';
  import MicOff from '@lucide/svelte/icons/mic-off';
  import X from '@lucide/svelte/icons/x';
  import Square from '@lucide/svelte/icons/square';
  import '../../i18n/parts/settings.use';
  import { isWebBuild } from '../../daemon/client';
  import { t, type Key } from '../../i18n.svelte';
  import { phoneOrMobile } from '../../mobile/phone.svelte';
  import { rec } from '../../record/record-state.svelte';
  import { vstate } from '../../voice/voice-state.svelte';
  import { voice } from '../../voice/voice.svelte';

  const failure = $derived<Key>(vstate.error === 'stt-unsupported' && isWebBuild() ? 'settings.voice.error.stt-unsupported-web' : `settings.voice.error.${vstate.error!}`);
  const label = $derived<Key>(vstate.error ? failure : vstate.muted ? 'settings.voice.muted' : vstate.suspended ? 'settings.voice.paused' : vstate.micWait ? 'settings.voice.micWait' : vstate.phase === 'off' ? 'settings.voice.transcribing' : `settings.voice.${vstate.phase as 'listening'}`);
  const live = $derived(!vstate.muted && !vstate.suspended && (vstate.phase === 'hearing' || vstate.phase === 'speaking'));
  const stacked = $derived(phoneOrMobile() && (vstate.kept || !!vstate.ignored || (!!vstate.error && vstate.phase !== 'off')));
</script>

<div class="pill" class:phone={phoneOrMobile()} class:lifted={rec.phase === 'recording'} class:err={!!vstate.error} class:stacked data-voice-pill role="status" aria-live="polite">
  <span class="dot" class:live class:muted={vstate.muted || vstate.suspended} class:speak={vstate.phase === 'speaking'} aria-hidden="true"></span>
  <span class="text">{vstate.ignored && !vstate.error ? t('settings.voice.ignored', { text: vstate.ignored }) : t(label)}</span>
  {#if vstate.kept}
    <button class="btn" onclick={() => voice.retry()}>{t('settings.voice.retry')}</button>
  {:else if vstate.ignored && !vstate.error}
    <button class="btn" onclick={() => voice.sendIgnored()}>{t('settings.voice.sendIgnored')}</button>
  {/if}
  {#if vstate.phase !== 'off'}
    <button class="icon-btn" aria-pressed={vstate.muted} aria-label={t(vstate.muted ? 'settings.voice.unmute' : 'settings.voice.mute')} title={t(vstate.muted ? 'settings.voice.unmute' : 'settings.voice.mute')} onclick={() => voice.toggleMute()}>
      {#if vstate.muted}<MicOff size={14} />{:else}<Mic size={14} />{/if}
    </button>
    <button class="icon-btn" aria-label={t('settings.voice.stop')} title={t('settings.voice.stop')} onclick={() => voice.stop()}><Square size={14} /></button>
  {/if}
  {#if vstate.error || vstate.kept || vstate.ignored}
    <button class="icon-btn" aria-label={t(vstate.kept ? 'settings.voice.discard' : 'settings.voice.dismiss')} title={t(vstate.kept ? 'settings.voice.discard' : 'settings.voice.dismiss')} onclick={() => voice.dismissError()}><X size={14} /></button>
  {/if}
</div>

<style>
  .pill {
    position: fixed;
    left: 50%;
    transform: translateX(-50%);
    bottom: calc(96px + var(--safe-bottom, env(safe-area-inset-bottom, 0px)));
    z-index: var(--z-record);
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 4px 6px 4px 12px;
    max-width: calc(100vw - 32px);
    border: 1px solid var(--border);
    border-radius: var(--radius-pill);
    background: var(--surface);
    box-shadow: var(--shadow-pop);
    font-size: var(--fs-sm);
  }
  .pill.phone {
    bottom: auto;
    top: calc(56px + var(--safe-top, env(safe-area-inset-top, 0px)));
    width: max-content;
  }
  .pill.lifted {
    bottom: calc(140px + var(--safe-bottom, env(safe-area-inset-bottom, 0px)));
  }
  .pill.phone.lifted {
    top: calc(100px + var(--safe-top, env(safe-area-inset-top, 0px)));
    bottom: auto;
  }
  .pill.err {
    border-color: var(--st-failed);
  }
  .text {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .pill.err .text {
    white-space: normal;
    max-width: min(52ch, calc(100vw - 150px));
  }
  .pill:not(.err) .text {
    white-space: nowrap;
  }
  .pill.phone.err,
  .pill.stacked {
    border-radius: var(--radius-lg);
  }
  .pill.stacked {
    flex-wrap: wrap;
    justify-content: flex-end;
    padding: 10px 6px 4px 12px;
  }
  .pill.stacked .text {
    flex: 1 0 calc(100% - 22px);
    max-width: calc(100% - 22px);
    white-space: normal;
    overflow-wrap: anywhere;
  }
  .dot {
    flex: none;
    width: 8px;
    height: 8px;
    border-radius: 50%;
    background: var(--accent);
  }
  .dot.speak {
    background: var(--st-done, var(--accent));
  }
  .dot.muted {
    background: var(--text-2);
  }
  .dot.live {
    animation: pulse 1.2s ease-in-out infinite;
  }
  @keyframes pulse {
    50% {
      transform: scale(1.5);
      opacity: 0.6;
    }
  }
  @media (prefers-reduced-motion: reduce) {
    .dot.live {
      animation: none;
    }
  }
</style>
