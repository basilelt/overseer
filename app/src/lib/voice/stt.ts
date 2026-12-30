import { voiceFetch } from './net';
import { encodeWav } from './wav';

export const CAPTURE_RATE = 16000;

export interface Utterance {
  pcm: Float32Array;
  rate: number;
}

export interface SttSession {
  finish(u: Utterance): Promise<string>;
  cancel(): void;
}

export interface Stt {
  readonly kind: 'browser' | 'endpoint';
  start(): SttSession;
}

export class SttError extends Error {
  constructor(
    readonly code: 'stt-unsupported' | 'stt-offline',
    message: string,
  ) {
    super(message);
  }
}

export interface SttConfig {
  mode: 'auto' | 'browser' | 'endpoint';
  url: string;
  key: string;
  model: string;
  lang: string;
}

export interface Recognition {
  continuous: boolean;
  interimResults: boolean;
  lang: string;
  onresult: ((ev: { results: ArrayLike<ArrayLike<{ transcript: string }>> }) => void) | null;
  onerror: ((ev: { error?: string }) => void) | null;
  onend: (() => void) | null;
  start(): void;
  stop(): void;
  abort(): void;
}

type RecognitionCtor = new () => Recognition;

export function recognitionCtor(w: Record<string, unknown> = globalThis as unknown as Record<string, unknown>): RecognitionCtor | null {
  return (w.SpeechRecognition ?? w.webkitSpeechRecognition ?? null) as RecognitionCtor | null;
}

export function pickStt(c: SttConfig, Ctor: RecognitionCtor | null = recognitionCtor(), fetcher: typeof fetch = voiceFetch): Stt | null {
  const endpoint = c.url.trim() ? endpointStt(c, fetcher) : null;
  if (c.mode === 'endpoint') return endpoint;
  if (c.mode === 'browser') return Ctor ? browserStt(Ctor, c.lang) : null;
  return endpoint ?? (Ctor ? browserStt(Ctor, c.lang) : null);
}

export function endpointStt(c: SttConfig, fetcher: typeof fetch): Stt {
  return {
    kind: 'endpoint',
    start() {
      const ctl = new AbortController();
      return {
        cancel: () => ctl.abort(),
        async finish(u) {
          const form = new FormData();
          form.set('file', new Blob([encodeWav(u.pcm, u.rate) as BlobPart], { type: 'audio/wav' }), 'speech.wav');
          form.set('model', c.model || 'whisper-1');
          form.set('response_format', 'json');
          if (c.lang) form.set('language', c.lang.split('-')[0]);
          let res: Response;
          try {
            res = await fetcher(c.url, { method: 'POST', body: form, signal: ctl.signal, headers: c.key ? { Authorization: `Bearer ${c.key}` } : undefined });
          } catch (e) {
            if (ctl.signal.aborted) return '';
            throw new SttError('stt-offline', String((e as Error)?.message ?? e));
          }
          if (!res.ok) throw new SttError('stt-offline', `HTTP ${res.status}`);
          const body = (await res.json().catch(() => null)) as { text?: unknown } | null;
          return typeof body?.text === 'string' ? body.text.trim() : '';
        },
      };
    },
  };
}

export function browserStt(Ctor: RecognitionCtor, lang: string): Stt {
  return {
    kind: 'browser',
    start() {
      let rec: Recognition | null = null;
      let text = '';
      let failed: SttError | null = null;
      let done: (() => void) | null = null;
      let ended = false;
      try {
        rec = new Ctor();
        rec.continuous = true;
        rec.interimResults = false;
        if (lang) rec.lang = lang;
        rec.onresult = (ev) => {
          let s = '';
          for (let i = 0; i < ev.results.length; i++) s += ev.results[i][0].transcript;
          text = s;
        };
        rec.onerror = (ev) => {
          const code = ev.error;
          if (code === 'not-allowed' || code === 'service-not-allowed' || code === 'language-not-supported') failed = new SttError('stt-unsupported', code);
          else if (code === 'network') failed = new SttError('stt-offline', code);
        };
        rec.onend = () => {
          ended = true;
          done?.();
        };
        rec.start();
      } catch (e) {
        failed = new SttError('stt-unsupported', String((e as Error)?.message ?? e));
        ended = true;
      }
      return {
        cancel() {
          rec?.abort();
        },
        finish() {
          return new Promise<string>((resolve, reject) => {
            const settle = () => (failed ? reject(failed) : resolve(text.trim()));
            if (ended) return settle();
            done = settle;
            try {
              rec?.stop();
            } catch {
              settle();
            }
          });
        },
      };
    },
  };
}
