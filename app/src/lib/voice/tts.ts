export interface Speaker {
  speak(text: string, lang: string, rate: number, onEnd: () => void): void;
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
    speak(text, lang, rate, onEnd) {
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
