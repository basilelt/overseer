export interface Speaker {
  speak(text: string, lang: string, rate: number, onEnd: () => void, onStart?: () => void): void;
  stop(): void;
  readonly supported: boolean;
}

export const CHUNK = 180;

export function chunks(text: string, max = CHUNK): string[] {
  const out: string[] = [];
  let cur = '';
  for (const s of text.match(/.+?(?:[.!?]+(?=\s)|$)\s*/g) ?? [text]) {
    if (cur && cur.length + s.length > max) {
      out.push(cur.trim());
      cur = '';
    }
    cur += s;
  }
  if (cur.trim()) out.push(cur.trim());
  return out;
}

export function browserSpeaker(synth: SpeechSynthesis | undefined = globalThis.speechSynthesis, Utter = globalThis.SpeechSynthesisUtterance): Speaker {
  let gen = 0;
  return {
    get supported() {
      return !!synth && !!Utter;
    },
    speak(text, lang, rate, onEnd, onStart) {
      if (!synth || !Utter || !text.trim()) return onEnd();
      synth.cancel();
      const mine = ++gen;
      const list = chunks(text);
      const next = (i: number) => {
        if (mine !== gen) return;
        if (i >= list.length) return onEnd();
        const u = new Utter(list[i]);
        if (lang) u.lang = lang;
        u.rate = rate;
        if (i === 0 && onStart) u.onstart = () => mine === gen && onStart();
        u.onend = () => next(i + 1);
        u.onerror = () => {
          if (mine === gen) onEnd();
        };
        synth.speak(u);
      };
      next(0);
    },
    stop() {
      gen++;
      synth?.cancel();
    },
  };
}

export interface NativeTts {
  speak(id: number, text: string, lang: string, rate: number): void;
  stop(): void;
}

interface EndTarget {
  addEventListener(type: string, fn: (e: Event) => void): void;
  removeEventListener(type: string, fn: (e: Event) => void): void;
}

let nextId = 0;

export function nativeSpeaker(bridge: NativeTts | undefined = (globalThis as { OverseerTts?: NativeTts }).OverseerTts, target: EndTarget = globalThis): Speaker {
  let off: (() => void) | null = null;
  const drop = () => {
    off?.();
    off = null;
  };
  return {
    get supported() {
      return !!bridge;
    },
    speak(text, lang, rate, onEnd, onStart) {
      drop();
      if (!bridge || !text.trim()) return onEnd();
      const id = ++nextId;
      const h = (e: Event) => {
        if ((e as CustomEvent<{ id: number }>).detail?.id !== id) return;
        drop();
        onEnd();
      };
      const s = (e: Event) => {
        if ((e as CustomEvent<{ id: number }>).detail?.id === id) onStart?.();
      };
      target.addEventListener('overseer:tts-end', h);
      target.addEventListener('overseer:tts-start', s);
      off = () => {
        target.removeEventListener('overseer:tts-end', h);
        target.removeEventListener('overseer:tts-start', s);
      };
      bridge.speak(id, text, lang, rate);
    },
    stop() {
      drop();
      bridge?.stop();
    },
  };
}

export function pickSpeaker(o: { synth?: SpeechSynthesis; bridge?: NativeTts; target?: EndTarget } = { synth: globalThis.speechSynthesis, bridge: (globalThis as { OverseerTts?: NativeTts }).OverseerTts }): Speaker & { kind: 'browser' | 'native' } {
  if (!o.synth && o.bridge) return Object.assign(nativeSpeaker(o.bridge, o.target), { kind: 'native' as const });
  return Object.assign(browserSpeaker(), { kind: 'browser' as const });
}
