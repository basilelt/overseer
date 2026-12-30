import { describe, expect, it, vi } from 'vitest';
import { detectStt, STT_PATH, STT_PORTS } from './detect';

const up = (ports: number[]) =>
  vi.fn(async (u: string | URL | Request) => {
    const port = Number(new URL(String(u)).port);
    if (!ports.includes(port)) throw new TypeError('refused');
    return new Response('');
  }) as unknown as typeof fetch;

describe('detectStt', () => {
  it('returns null when nothing listens on the usual ports', async () => {
    expect(await detectStt(up([]))).toBeNull();
  });

  it('returns the transcription URL of the first port that answers', async () => {
    expect(await detectStt(up([8080, 9000]))).toBe(`http://127.0.0.1:8080${STT_PATH}`);
  });

  it('probes every usual port once, without reading the page', async () => {
    const f = up([]);
    await detectStt(f);
    expect(f).toHaveBeenCalledTimes(STT_PORTS.length);
    expect((f as unknown as ReturnType<typeof vi.fn>).mock.calls[0][1]).toMatchObject({ mode: 'no-cors' });
  });

  it('gives up on a port that hangs', async () => {
    vi.useFakeTimers();
    const hang = vi.fn((_u: unknown, init?: RequestInit) => new Promise((_, rej) => init?.signal?.addEventListener('abort', () => rej(new Error('aborted'))))) as unknown as typeof fetch;
    const p = detectStt(hang, 800);
    await vi.advanceTimersByTimeAsync(800);
    expect(await p).toBeNull();
    vi.useRealTimers();
  });
});
