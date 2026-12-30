import type { Phase, VoiceError } from './turn';

export const vstate = $state<{ phase: Phase; muted: boolean; suspended: boolean; error: VoiceError | null }>({ phase: 'off', muted: false, suspended: false, error: null });
