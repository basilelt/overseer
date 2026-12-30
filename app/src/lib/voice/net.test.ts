import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

const invoke = vi.hoisted(() => vi.fn());
vi.mock('@tauri-apps/api/core', () => ({ invoke }));

const { tauriFetch, voiceFetch } = await import('./net');

const outcome = (p: Promise<unknown>) => p.then(() => 'resolved', (e: Error) => `${e.name}: ${e.message}`);

beforeEach(() => {
  invoke.mockReset();
});
afterEach(() => {
  vi.unstubAllGlobals();
});

describe('tauriFetch', () => {
  it('posts a form through the native command with its boundary, key and base64 body', async () => {
    invoke.mockResolvedValue({ status: 200, body: '{"text":"hi"}' });
    const form = new FormData();
    form.set('model', 'm');
    form.set('file', new Blob([new Uint8Array([1, 2, 3])], { type: 'audio/wav' }), 's.wav');
    const res = await tauriFetch('http://srv/v1/audio/transcriptions', { method: 'POST', body: form, headers: { Authorization: 'Bearer k' } });
    expect(await res.json()).toEqual({ text: 'hi' });
    const [cmd, args] = invoke.mock.calls[0] as [string, { url: string; contentType: string; key: string; body: string }];
    expect(cmd).toBe('voice_post');
    expect(args.url).toBe('http://srv/v1/audio/transcriptions');
    expect(args.contentType).toMatch(/^multipart\/form-data; boundary=/);
    expect(args.key).toBe('k');
    expect(atob(args.body)).toContain('name="model"');
  });

  it('sends no key when there is no Authorization header', async () => {
    invoke.mockResolvedValue({ status: 200, body: '' });
    await tauriFetch('http://srv', { method: 'POST', body: new Blob(['x']) });
    expect(invoke.mock.calls[0][1].key).toBeNull();
  });

  it('keeps the HTTP status of a failing server', async () => {
    invoke.mockResolvedValue({ status: 503, body: 'down' });
    const res = await tauriFetch('http://srv', { method: 'POST', body: new Blob(['x']) });
    expect(res.ok).toBe(false);
    expect(res.status).toBe(503);
  });

  it('turns a native failure into a network error', async () => {
    invoke.mockImplementation(() => Promise.reject(new Error('connection refused')));
    expect(await outcome(tauriFetch('http://srv', { method: 'POST', body: new Blob(['x']) }))).toBe('TypeError: Error: connection refused');
  });

  it('rejects with an abort when the signal fires first', async () => {
    invoke.mockImplementation(() => new Promise(() => {}));
    const ctl = new AbortController();
    const p = tauriFetch('http://srv', { method: 'POST', body: new Blob(['x']), signal: ctl.signal });
    await vi.waitFor(() => expect(invoke).toHaveBeenCalled());
    ctl.abort();
    expect(await outcome(p)).toBe('AbortError: aborted');
  });

  it('rejects at once when already aborted', async () => {
    const ctl = new AbortController();
    ctl.abort();
    expect(await outcome(tauriFetch('http://srv', { method: 'POST', body: new Blob(['x']), signal: ctl.signal }))).toBe('AbortError: aborted');
    expect(invoke).not.toHaveBeenCalled();
  });

  it('probes with a bodiless request and reports a refused port', async () => {
    invoke.mockResolvedValueOnce(true).mockResolvedValueOnce(false);
    expect((await tauriFetch('http://127.0.0.1:8080/v1/models', { mode: 'no-cors' })).ok).toBe(true);
    expect(invoke).toHaveBeenLastCalledWith('voice_probe', { url: 'http://127.0.0.1:8080/v1/models' });
    expect(await outcome(tauriFetch('http://127.0.0.1:9/v1/models'))).toBe('TypeError: connection refused');
  });

  it('encodes a body larger than one chunk', async () => {
    invoke.mockResolvedValue({ status: 200, body: '' });
    const big = new Uint8Array(100_000).fill(65);
    await tauriFetch('http://srv', { method: 'POST', body: new Blob([big]) });
    expect(atob(invoke.mock.calls[0][1].body)).toHaveLength(100_000);
  });
});

describe('tauriFetch abort handling', () => {
  it('removes its abort listener once the request has settled', async () => {
    invoke.mockResolvedValue({ status: 200, body: 'x' });
    const ac = new AbortController();
    const rm = vi.spyOn(ac.signal, 'removeEventListener');
    await tauriFetch('http://srv', { method: 'POST', body: 'a', signal: ac.signal });
    expect(rm).toHaveBeenCalledWith('abort', expect.any(Function));
  });

  it('does not call the native post when aborted while the body is read', async () => {
    const ac = new AbortController();
    const p = tauriFetch('http://srv', { method: 'POST', body: new Blob(['a']), signal: ac.signal });
    ac.abort();
    await expect(p).rejects.toMatchObject({ name: 'AbortError' });
    expect(invoke).not.toHaveBeenCalled();
  });
});

describe('voiceFetch', () => {
  it('uses the browser fetch outside the native app', async () => {
    const f = vi.fn(async () => new Response('ok'));
    vi.stubGlobal('fetch', f);
    await voiceFetch('http://srv/x', { method: 'POST', body: 'a' });
    expect(f).toHaveBeenCalledWith('http://srv/x', { method: 'POST', body: 'a' });
    expect(invoke).not.toHaveBeenCalled();
  });

  it('goes through the native commands inside the app', async () => {
    vi.stubGlobal('window', { __TAURI_INTERNALS__: {} });
    invoke.mockResolvedValue(true);
    await voiceFetch('http://127.0.0.1:8000/v1/models');
    expect(invoke).toHaveBeenCalledWith('voice_probe', { url: 'http://127.0.0.1:8000/v1/models' });
  });
});
