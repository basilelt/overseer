import type { Phase, VoiceError } from './turn';

export const vstate = $state<{ phase: Phase; muted: boolean; suspended: boolean; error: VoiceError | null; micWait: boolean; kept: number; ignored: string }>({ phase: 'off', muted: false, suspended: false, error: null, micWait: false, kept: 0, ignored: '' });
