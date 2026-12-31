import { KEY_VOICE_KEPT, readItem } from './storage';

export function bootLazy(restoreReview: boolean, voice: boolean, main = true) {
  if (restoreReview) void import('./git/live-actions').then((m) => m.restoreLiveReview());
  const kept = main && !!readItem(KEY_VOICE_KEPT);
  if (voice || kept)
    void import('./voice/voice.svelte').then((m) => {
      if (kept) void m.voice.restoreKept();
      if (voice) m.voice.start();
    });
}
