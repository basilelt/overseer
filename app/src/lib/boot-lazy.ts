export function bootLazy(restoreReview: boolean, voice: boolean) {
  if (restoreReview) void import('./git/live-actions').then((m) => m.restoreLiveReview());
  if (voice) void import('./voice/voice.svelte').then((m) => m.voice.start());
}
