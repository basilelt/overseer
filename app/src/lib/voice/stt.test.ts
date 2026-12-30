import { describe, expect, it, vi } from 'vitest';
import { browserStt, endpointStt, pickStt, SttError, type Recognition, type SttConfig } from './stt';

const cfg: SttConfig = { mode: 'auto', url: '', key: '', model: '', lang: '' };
const utt = { pcm: new Float32Array(1600), rate: 16000 };

class Fake implements Recognition {
  static last: Fake;
  continuous = false;
  interimResults = true;
  lang = '';
  onresult: Recognition['onresult'] = null;
  onerror: Recognition['onerror'] = null;
  onend: Recognition['onend'] = null;
  started = false;
  aborted = false;
  constructor() {
    Fake.last = this;
  }
  start() {
    this.started = true;
  }
  stop() {
    this.onend?.();
  }
  abort() {
    this.aborted = true;
  }
}

describe('pickStt', () => {
  it('prefers a configured server in auto mode, else this device, else nothing', () => {
    expect(pickStt({ ...cfg, url: 'http://x' }, Fake)?.kind).toBe('endpoint');
    expect(pickStt(cfg, Fake)?.kind).toBe('browser');
    expect(pickStt(cfg, null)).toBeNull();
  });

  it('honours an explicit mode and never falls back from it', () => {
    expect(pickStt({ ...cfg, mode: 'endpoint' }, Fake)).toBeNull();
    expect(pickStt({ ...cfg, mode: 'endpoint', url: 'http://x' }, Fake)?.kind).toBe('endpoint');
    expect(pickStt({ ...cfg, mode: 'browser', url: 'http://x' }, Fake)?.kind).toBe('browser');
    expect(pickStt({ ...cfg, mode: 'browser' }, null)).toBeNull();
  });
});

describe('endpointStt', () => {
  const ok = (body: unknown, status = 200) => vi.fn(async () => new Response(JSON.stringify(body), { status }));

  it('posts the wav as multipart with the model, language and key and returns the text', async () => {
    const f = ok({ text: ' hello there ' });
    const stt = endpointStt({ ...cfg, url: 'http://srv/v1/audio/transcriptions', key: 'k', model: 'small', lang: 'fr-FR' }, f as unknown as typeof fetch);
    expect(await stt.start().finish(utt)).toBe('hello there');
    const [url, init] = f.mock.calls[0] as unknown as [string, RequestInit];
    expect(url).toBe('http://srv/v1/audio/transcriptions');
    expect(init.method).toBe('POST');
    expect((init.headers as Record<string, string>).Authorization).toBe('Bearer k');
    const form = init.body as FormData;
    expect(form.get('model')).toBe('small');
    expect(form.get('language')).toBe('fr');
    expect((form.get('file') as File).type).toBe('audio/wav');
  });

  it('defaults the model and sends no key header when there is none', async () => {
    const f = ok({ text: 'x' });
    await endpointStt({ ...cfg, url: 'u' }, f as unknown as typeof fetch).start().finish(utt);
    const init = (f.mock.calls[0] as unknown as [string, RequestInit])[1];
    expect((init.body as FormData).get('model')).toBe('whisper-1');
    expect(init.headers).toBeUndefined();
  });

  it('reports the server as offline on a network error and on HTTP errors', async () => {
    const down = endpointStt({ ...cfg, url: 'u' }, vi.fn(async () => Promise.reject(new TypeError('failed'))) as unknown as typeof fetch);
    await expect(down.start().finish(utt)).rejects.toMatchObject({ code: 'stt-offline' });
    const bad = endpointStt({ ...cfg, url: 'u' }, ok({}, 500) as unknown as typeof fetch);
    await expect(bad.start().finish(utt)).rejects.toBeInstanceOf(SttError);
  });

  it('reports an answer without text as a failure, so the words are not lost', async () => {
    for (const body of ['nope', '{}']) {
      const odd = endpointStt({ ...cfg, url: 'u' }, vi.fn(async () => new Response(body)) as unknown as typeof fetch);
      await expect(odd.start().finish(utt)).rejects.toMatchObject({ code: 'stt-offline' });
    }
  });

  it('returns nothing when cancelled', async () => {
    let reject: (e: unknown) => void = () => {};
    const slow = endpointStt({ ...cfg, url: 'u' }, vi.fn(() => new Promise((_, r) => (reject = r))) as unknown as typeof fetch);
    const s = slow.start();
    const p = s.finish(utt);
    s.cancel();
    reject(new DOMException('aborted', 'AbortError'));
    expect(await p).toBe('');
  });
});

describe('browserStt', () => {
  it('starts recognition at the start of speech and returns the final text on finish', async () => {
    const s = browserStt(Fake, 'fr').start();
    const r = Fake.last;
    expect(r).toMatchObject({ started: true, continuous: true, interimResults: false, lang: 'fr' });
    r.onresult?.({ results: [[{ transcript: 'bonjour ' }], [{ transcript: 'le monde' }]] });
    expect(await s.finish(utt)).toBe('bonjour le monde');
  });

  it('goes on with everything heard so far when the browser ends recognition by itself', async () => {
    const s = browserStt(Fake, '').start();
    const r = Fake.last;
    r.onresult?.({ results: [[{ transcript: 'first part' }]] });
    r.started = false;
    r.onend?.();
    expect(r.started).toBe(true);
    r.onresult?.({ results: [[{ transcript: 'second part' }]] });
    expect(await s.finish(utt)).toBe('first part second part');
  });

  it('gives up restarting a recognition that ends at once every time, and fails with what it has', async () => {
    const s = browserStt(Fake, '').start();
    const r = Fake.last;
    r.onresult?.({ results: [[{ transcript: 'hi' }]] });
    let starts = 0;
    r.start = () => void starts++;
    for (let i = 0; i < 10; i++) r.onend?.();
    expect(starts).toBe(2);
    expect(s.heard?.()).toBe('hi');
    await expect(s.finish(utt)).rejects.toMatchObject({ code: 'stt-offline', partial: 'hi' });
  });

  it('fails instead of hearing nothing when the browser cannot capture the microphone', async () => {
    const s = browserStt(Fake, '').start();
    Fake.last.onerror?.({ error: 'audio-capture' });
    Fake.last.onend?.();
    await expect(s.finish(utt)).rejects.toMatchObject({ code: 'stt-offline', partial: '' });
  });

  it('does not start again after a cancel or a failure', async () => {
    const s = browserStt(Fake, '').start();
    s.cancel();
    Fake.last.started = false;
    Fake.last.onend?.();
    expect(Fake.last.started).toBe(false);
    const f = browserStt(Fake, '').start();
    Fake.last.onresult?.({ results: [[{ transcript: 'half a sentence' }]] });
    Fake.last.onerror?.({ error: 'network' });
    Fake.last.started = false;
    Fake.last.onend?.();
    expect(Fake.last.started).toBe(false);
    await expect(f.finish(utt)).rejects.toMatchObject({ code: 'stt-offline', partial: 'half a sentence' });
  });

  it('maps service errors to unsupported or offline', async () => {
    for (const [error, code] of [['not-allowed', 'stt-unsupported'], ['language-not-supported', 'stt-unsupported'], ['network', 'stt-offline']] as const) {
      const s = browserStt(Fake, '').start();
      Fake.last.onerror?.({ error });
      await expect(s.finish(utt)).rejects.toMatchObject({ code });
    }
    const quiet = browserStt(Fake, '').start();
    Fake.last.onerror?.({ error: 'no-speech' });
    expect(await quiet.finish(utt)).toBe('');
  });

  it('is unsupported when the recognizer throws on start, and cancels by aborting', async () => {
    class Boom extends Fake {
      override start(): void {
        throw new Error('busy');
      }
    }
    await expect(browserStt(Boom, '').start().finish(utt)).rejects.toMatchObject({ code: 'stt-unsupported' });
    const s = browserStt(Fake, '').start();
    s.cancel();
    expect(Fake.last.aborted).toBe(true);
  });

  it('settles with what it has when stop throws', async () => {
    class Stuck extends Fake {
      override stop(): void {
        throw new Error('x');
      }
    }
    const s = browserStt(Stuck, '').start();
    Stuck.last.onresult?.({ results: [[{ transcript: 'kept' }]] });
    expect(await s.finish(utt)).toBe('kept');
  });
});
