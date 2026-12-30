export type Phase = 'off' | 'listening' | 'hearing' | 'transcribing' | 'waiting' | 'speaking';
export type VoiceError = 'mic-denied' | 'mic-unavailable' | 'mic-lost' | 'stt-unsupported' | 'stt-offline' | 'send-failed' | 'no-session';

export interface TurnState {
  phase: Phase;
  muted: boolean;
  suspended: boolean;
  error: VoiceError | null;
  carry: string;
  pending: number;
}

export type TurnEvent =
  | { type: 'enable' }
  | { type: 'disable' }
  | { type: 'mute' }
  | { type: 'unmute' }
  | { type: 'suspend' }
  | { type: 'resume' }
  | { type: 'speechStart' }
  | { type: 'speechEnd' }
  | { type: 'noSpeech' }
  | { type: 'transcript'; text: string }
  | { type: 'sttFailed'; error: 'stt-unsupported' | 'stt-offline' }
  | { type: 'sendFailed'; reason?: 'no-session' }
  | { type: 'reply'; text: string }
  | { type: 'speakEnd' }
  | { type: 'micFailed'; error: 'mic-denied' | 'mic-unavailable' | 'mic-lost' }
  | { type: 'dismissError' };

export type Effect =
  | { kind: 'openMic' }
  | { kind: 'closeMic' }
  | { kind: 'startCapture' }
  | { kind: 'finishCapture' }
  | { kind: 'discardCapture' }
  | { kind: 'cancelStt' }
  | { kind: 'send'; text: string }
  | { kind: 'speak'; text: string }
  | { kind: 'stopSpeech' };

export interface Step {
  state: TurnState;
  effects: Effect[];
}

export const INITIAL: TurnState = { phase: 'off', muted: false, suspended: false, error: null, carry: '', pending: 0 };

const FILLER_WORD = /^(?:uh+|um+|hm+|mm+|ah+|oh+|eh+|er+)$/i;

export function isFiller(text: string): boolean {
  return text.split(/[\s.,!?…-]+/).every((w) => !w || FILLER_WORD.test(w));
}

export function micOpen(s: TurnState): boolean {
  return s.phase !== 'off' && !s.muted && !s.suspended;
}

const stay = (state: TurnState): Step => ({ state, effects: [] });

function settle(s: TurnState, raw: string): Step {
  if (s.phase === 'off') return stay(s);
  const text = raw.trim();
  const pending = Math.max(0, s.pending - 1);
  const carry = isFiller(text) ? s.carry : [s.carry, text].filter(Boolean).join(' ');
  if (s.phase === 'hearing' || pending > 0) return { state: { ...s, pending, carry }, effects: [] };
  if (s.phase !== 'transcribing') return { state: { ...s, pending, carry }, effects: [] };
  if (!carry) return { state: { ...s, pending, phase: 'listening', carry: '' }, effects: [] };
  return { state: { ...s, pending, phase: 'waiting', carry: '', error: s.error === 'stt-offline' ? null : s.error }, effects: [{ kind: 'send', text: carry }] };
}

function reopen(next: TurnState, prev: TurnState): Effect[] {
  return !micOpen(prev) && micOpen(next) ? [{ kind: 'openMic' }] : [];
}

function closing(next: TurnState, prev: TurnState): Effect[] {
  if (!micOpen(prev) || micOpen(next)) return [];
  const out: Effect[] = [];
  if (prev.phase === 'hearing') out.push({ kind: 'discardCapture' });
  out.push({ kind: 'closeMic' });
  return out;
}

export function step(s: TurnState, e: TurnEvent): Step {
  switch (e.type) {
    case 'enable':
      if (s.phase !== 'off') return stay(s);
      return { state: { ...INITIAL, phase: 'listening', muted: false, suspended: s.suspended }, effects: s.suspended ? [] : [{ kind: 'openMic' }] };
    case 'disable': {
      if (s.phase === 'off') return stay(s);
      const effects: Effect[] = [{ kind: 'stopSpeech' }, { kind: 'cancelStt' }, ...(s.phase === 'hearing' ? [{ kind: 'discardCapture' } as Effect] : []), ...(micOpen(s) ? [{ kind: 'closeMic' } as Effect] : [])];
      return { state: { ...INITIAL, suspended: s.suspended }, effects };
    }
    case 'mute': {
      if (s.phase === 'off' || s.muted) return stay(s);
      const state: TurnState = { ...s, phase: 'listening', muted: true, carry: '', pending: 0 };
      return { state, effects: [{ kind: 'stopSpeech' }, { kind: 'cancelStt' }, ...closing(state, s)] };
    }
    case 'unmute': {
      if (s.phase === 'off' || !s.muted) return stay(s);
      const state = { ...s, muted: false };
      return { state, effects: reopen(state, s) };
    }
    case 'suspend': {
      if (s.suspended) return stay(s);
      const phase = s.phase === 'hearing' ? (s.pending > 0 ? 'transcribing' : 'listening') : s.phase;
      const state = { ...s, phase, suspended: true } as TurnState;
      return { state, effects: closing(state, s) };
    }
    case 'resume': {
      if (!s.suspended) return stay(s);
      const state = { ...s, suspended: false };
      return { state, effects: reopen(state, s) };
    }
    case 'speechStart': {
      if (!micOpen(s)) return stay(s);
      if (s.phase === 'listening' || s.phase === 'waiting' || s.phase === 'transcribing') return { state: { ...s, phase: 'hearing' }, effects: [{ kind: 'startCapture' }] };
      if (s.phase === 'speaking') return { state: { ...s, phase: 'hearing' }, effects: [{ kind: 'stopSpeech' }, { kind: 'startCapture' }] };
      return stay(s);
    }
    case 'speechEnd':
      if (s.phase !== 'hearing') return stay(s);
      return { state: { ...s, phase: 'transcribing', pending: s.pending + 1 }, effects: [{ kind: 'finishCapture' }] };
    case 'noSpeech':
      return settle(s, '');
    case 'transcript':
      return settle(s, e.text);
    case 'sttFailed': {
      if (s.phase === 'off') return stay(s);
      if (e.error === 'stt-unsupported') return { state: { ...INITIAL, error: e.error, suspended: s.suspended }, effects: [{ kind: 'stopSpeech' }, { kind: 'cancelStt' }, ...(s.phase === 'hearing' ? [{ kind: 'discardCapture' } as Effect] : []), ...(micOpen(s) ? [{ kind: 'closeMic' } as Effect] : [])] };
      const rest = settle({ ...s, error: e.error }, '');
      return rest;
    }
    case 'sendFailed':
      if (s.phase !== 'waiting') return stay(s);
      return { state: { ...s, phase: 'listening', error: e.reason ?? 'send-failed' }, effects: [] };
    case 'reply': {
      if (s.phase === 'off' || s.phase === 'hearing' || s.phase === 'transcribing') return stay(s);
      if (s.phase !== 'waiting' && s.phase !== 'listening') return stay(s);
      if (!e.text.trim() || s.muted || s.suspended) return { state: { ...s, phase: 'listening' }, effects: [] };
      return { state: { ...s, phase: 'speaking' }, effects: [{ kind: 'speak', text: e.text }] };
    }
    case 'speakEnd':
      if (s.phase !== 'speaking') return stay(s);
      return { state: { ...s, phase: 'listening' }, effects: [] };
    case 'micFailed': {
      if (s.phase === 'off') return stay(s);
      return { state: { ...INITIAL, error: e.error, suspended: s.suspended }, effects: [{ kind: 'stopSpeech' }, { kind: 'cancelStt' }, { kind: 'closeMic' }] };
    }
    case 'dismissError':
      return s.error ? stay({ ...s, error: null }) : stay(s);
  }
}
