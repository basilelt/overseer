export type Phase = 'off' | 'listening' | 'hearing' | 'transcribing' | 'waiting' | 'speaking';
export type SttFailure = 'stt-unsupported' | 'stt-offline' | 'stt-lost' | 'stt-partial';
export type VoiceError = 'mic-denied' | 'mic-unavailable' | 'mic-lost' | 'mic-blocked' | SttFailure | 'send-failed' | 'no-session';

export interface Said {
  text: string;
  to: string | null;
}

export interface TurnState {
  phase: Phase;
  muted: boolean;
  suspended: boolean;
  error: VoiceError | null;
  carry: Said | null;
  pending: number;
  awaiting: number;
  unread: string[];
  kept: number;
  ignored: Said | null;
}

export type TurnEvent =
  | { type: 'enable' }
  | { type: 'disable' }
  | { type: 'mute' }
  | { type: 'unmute' }
  | { type: 'suspend' }
  | { type: 'resume' }
  | { type: 'speechStart' }
  | { type: 'speechSplit' }
  | { type: 'speechEnd' }
  | { type: 'noSpeech' }
  | ({ type: 'transcript'; draft?: boolean } & Said)
  | ({ type: 'ignored' } & Said)
  | { type: 'sendIgnored' }
  | ({ type: 'recovered'; draft?: boolean } & Said)
  | { type: 'retry' }
  | { type: 'noSession' }
  | { type: 'sttFailed'; error: SttFailure | 'no-session' }
  | { type: 'kept'; n: number }
  | { type: 'sendFailed'; reason?: 'no-session' }
  | { type: 'reply'; text: string; more?: boolean }
  | { type: 'speakEnd' }
  | { type: 'micFailed'; error: 'mic-denied' | 'mic-unavailable' | 'mic-lost' | 'mic-blocked' }
  | { type: 'dismissError' };

export type Effect =
  | { kind: 'openMic' }
  | { kind: 'closeMic' }
  | { kind: 'startCapture'; more?: boolean }
  | { kind: 'finishCapture'; draft?: boolean }
  | { kind: 'stopWaiting' }
  | { kind: 'dropKept' }
  | ({ kind: 'send' } & Said)
  | ({ kind: 'draft' } & Said)
  | { kind: 'speak'; text: string }
  | { kind: 'stopSpeech' };

export interface Step {
  state: TurnState;
  effects: Effect[];
}

export const INITIAL: TurnState = { phase: 'off', muted: false, suspended: false, error: null, carry: null, pending: 0, awaiting: 0, unread: [], kept: 0, ignored: null };

const FILLER_WORD = /^(?:uh+|um+|hm+|mm+|ah+|oh+|eh+|er+)$/i;

export function isFiller(text: string): boolean {
  return text.split(/[\s.,!?…-]+/).every((w) => !w || FILLER_WORD.test(w));
}

export function micOpen(s: TurnState): boolean {
  return s.phase !== 'off' && !s.muted && !s.suspended;
}

const stay = (state: TurnState): Step => ({ state, effects: [] });

/** Nothing is being said any more: send what was said, then read what arrived meanwhile. */
function rest(s: TurnState, effects: Effect[] = []): Step {
  if (s.phase === 'off') return s.pending || !s.carry ? { state: s, effects } : { state: { ...s, carry: null }, effects: [...effects, { kind: 'draft', ...s.carry }] };
  if (s.phase === 'hearing') return { state: s, effects };
  if (s.pending > 0) return { state: { ...s, phase: 'transcribing' }, effects };
  if (s.carry) {
    effects.push({ kind: 'send', ...s.carry });
    s = { ...s, carry: null, awaiting: s.awaiting + 1 };
  }
  if (s.phase === 'speaking') return { state: s, effects };
  if (s.unread.length && micOpen(s)) {
    const [text, ...unread] = s.unread;
    return { state: { ...s, phase: 'speaking', unread }, effects: [...effects, { kind: 'speak', text }] };
  }
  return { state: { ...s, phase: s.awaiting > 0 ? 'waiting' : 'listening' }, effects };
}

const PASSING: readonly (VoiceError | null)[] = ['stt-offline', 'stt-lost', 'stt-partial', 'send-failed', 'no-session'];

function said(s: TurnState, e: Said & { draft?: boolean }): Step {
  const text = e.text.trim();
  const next = { ...s, pending: Math.max(0, s.pending - 1), error: !s.kept && PASSING.includes(s.error) ? null : s.error };
  if (isFiller(text)) return rest(next);
  const same = s.carry && s.carry.to === e.to;
  const whole: Said = { to: e.to, text: same ? `${s.carry!.text} ${text}` : text };
  const effects: Effect[] = s.carry && !same ? [{ kind: 'send', ...s.carry }] : [];
  const sent = effects.length;
  if (s.phase === 'off' || e.draft) return rest({ ...next, carry: null, awaiting: s.awaiting + sent, ignored: null }, [...effects, { kind: 'draft', ...whole }]);
  return rest({ ...next, carry: whole, awaiting: s.awaiting + sent, ignored: null }, effects);
}

const listening = (s: TurnState, effects: Effect[]) => (micOpen(s) ? effects : []);

function off(s: TurnState, error: VoiceError | null): Step {
  const hearing = s.phase === 'hearing';
  const effects: Effect[] = [
    { kind: 'stopSpeech' },
    { kind: 'stopWaiting' },
    ...(hearing ? [{ kind: 'finishCapture', draft: true } as Effect] : []),
    ...listening(s, [{ kind: 'closeMic' }]),
    ...(s.carry && !hearing && !s.pending ? [{ kind: 'draft', ...s.carry } as Effect] : []),
  ];
  const pending = s.pending + (hearing ? 1 : 0);
  return { state: { ...INITIAL, suspended: s.suspended, error, kept: s.kept, pending, carry: pending ? s.carry : null }, effects };
}

export function step(s: TurnState, e: TurnEvent): Step {
  switch (e.type) {
    case 'enable':
      if (s.phase !== 'off') return stay(s);
      return { state: { ...INITIAL, phase: s.pending ? 'transcribing' : 'listening', suspended: s.suspended, pending: s.pending, carry: s.carry, kept: s.kept, error: s.kept ? s.error : null }, effects: s.suspended ? [] : [{ kind: 'openMic' }] };
    case 'disable':
      return s.phase === 'off' ? stay(s) : off(s, s.kept ? (s.error ?? 'stt-offline') : null);
    case 'mute': {
      if (s.phase === 'off' || s.muted) return stay(s);
      const hearing = s.phase === 'hearing';
      const next: TurnState = { ...s, muted: true, phase: 'listening', pending: s.pending + (hearing ? 1 : 0) };
      return rest(next, [{ kind: 'stopSpeech' }, ...(hearing ? [{ kind: 'finishCapture', draft: true } as Effect] : []), ...listening(s, [{ kind: 'closeMic' }])]);
    }
    case 'unmute': {
      if (s.phase === 'off' || !s.muted) return stay(s);
      const next = { ...s, muted: false };
      return rest(next, listening(next, [{ kind: 'openMic' }]));
    }
    case 'suspend': {
      if (s.suspended) return stay(s);
      if (s.phase === 'off') return stay({ ...s, suspended: true });
      const hearing = s.phase === 'hearing';
      const next: TurnState = { ...s, suspended: true, phase: hearing ? 'transcribing' : s.phase, pending: s.pending + (hearing ? 1 : 0) };
      return rest(next, [...(hearing ? [{ kind: 'finishCapture' } as Effect] : []), ...listening(s, [{ kind: 'closeMic' }])]);
    }
    case 'resume': {
      if (!s.suspended) return stay(s);
      const next = { ...s, suspended: false };
      return rest(next, listening(next, [{ kind: 'openMic' }]));
    }
    case 'speechStart':
      if (!micOpen(s) || s.phase === 'hearing') return stay(s);
      return { state: { ...s, phase: 'hearing' }, effects: [...(s.phase === 'speaking' ? [{ kind: 'stopSpeech' } as Effect] : []), { kind: 'startCapture' }] };
    case 'speechSplit':
      if (s.phase !== 'hearing') return stay(s);
      return { state: { ...s, pending: s.pending + 1 }, effects: [{ kind: 'finishCapture' }, { kind: 'startCapture', more: true }] };
    case 'speechEnd':
      if (s.phase !== 'hearing') return stay(s);
      return { state: { ...s, phase: 'transcribing', pending: s.pending + 1 }, effects: [{ kind: 'finishCapture' }] };
    case 'noSpeech':
      return rest({ ...s, pending: Math.max(0, s.pending - 1) });
    case 'transcript':
      return said(s, e);
    case 'ignored':
      return rest({ ...s, pending: Math.max(0, s.pending - 1), ignored: s.phase === 'off' ? null : { text: e.text, to: e.to } });
    case 'sendIgnored':
      if (!s.ignored) return stay(s);
      return said({ ...s, pending: s.pending + 1 }, s.ignored);
    case 'sttFailed': {
      const next = { ...s, pending: Math.max(0, s.pending - 1), error: e.error };
      if (e.error === 'stt-unsupported' && s.phase !== 'off') return off(next, e.error);
      return rest(next);
    }
    case 'recovered':
      return said({ ...s, pending: s.pending + 1 }, e);
    case 'retry':
      return s.kept ? stay({ ...s, error: null, pending: s.pending + 1, phase: s.phase === 'listening' || s.phase === 'waiting' ? 'transcribing' : s.phase }) : stay(s);
    case 'noSession':
      return stay({ ...s, error: 'no-session' });
    case 'kept': {
      const solved = !e.n && (s.error === 'stt-offline' || s.error === 'stt-unsupported' || s.error === 'no-session');
      return stay({ ...s, kept: e.n, error: solved ? null : s.error });
    }
    case 'sendFailed':
      return rest({ ...s, awaiting: Math.max(0, s.awaiting - 1), error: e.reason ?? 'send-failed' });
    case 'reply': {
      if (s.phase === 'off') return stay(s);
      const text = e.text.trim();
      return rest({ ...s, awaiting: e.more ? s.awaiting : Math.max(0, s.awaiting - 1), unread: text ? [...s.unread, text] : s.unread });
    }
    case 'speakEnd':
      return s.phase === 'speaking' ? rest({ ...s, phase: 'listening' }) : stay(s);
    case 'micFailed':
      return s.phase === 'off' ? stay(s) : off(s, e.error);
    case 'dismissError':
      if (!s.error && !s.kept && !s.ignored) return stay(s);
      return { state: { ...s, error: null, kept: 0, ignored: null }, effects: s.kept ? [{ kind: 'dropKept' }] : [] };
  }
}
