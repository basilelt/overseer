import type { Phase, VoiceError } from './turn';

export const vstate = $state<{ phase: Phase; muted: boolean; suspended: boolean; error: VoiceError | null; micWait: boolean }>({ phase: 'off', muted: false, suspended: false, error: null, micWait: false });
