import { describe, expect, it } from 'vitest';
import { MockDaemon } from '../daemon/mock';
import { loadProofFile, type Called } from '../proof/proof';
import type { Proof } from '../types';

const THUMB_BUDGET_BYTES = 25_000;

function strip(n: number) {
  const m = new MockDaemon({ live: false, delayMs: 0 });
  const task = m.tasks.find((t) => m.proofs.has(t.id))!;
  const base = `/v1/tasks/${task.id}/proofs`;
  const seen: string[] = [];
  let bytes = 0;
  const call: Called = async <T,>(method: string, path: string) => {
    seen.push(path);
    const r = await m.request<T>(method, path);
    bytes += JSON.stringify(r).length;
    return r;
  };
  const proofs = (m.proofs.get(task.id) ?? []).map((p) => p.meta);
  const many: Proof[] = Array.from({ length: n }, (_, i) => ({ ...proofs[i % proofs.length], id: proofs[i % proofs.length].id }));
  return { call, base, many, seen, bytes: () => bytes };
}

describe('visual proof strip transfer', () => {
  it('asks for thumbnails only, never a full file, when the strip draws', async () => {
    const s = strip(3);
    await Promise.all(s.many.map((p) => loadProofFile(s.call, s.base, p, true)));
    expect(s.seen.length).toBe(3);
    expect(s.seen.every((p) => p.endsWith('/thumb'))).toBe(true);
  });

  it('keeps every thumbnail reply under its byte budget', async () => {
    const s = strip(3);
    for (const p of s.many) await loadProofFile(s.call, s.base, p, true);
    expect(s.bytes()).toBeLessThan(3 * THUMB_BUDGET_BYTES);
  });

  it('scales linearly with the number of proofs', async () => {
    const one = strip(1);
    await loadProofFile(one.call, one.base, one.many[0], true);
    const ten = strip(10);
    for (const p of ten.many) await loadProofFile(ten.call, ten.base, p, true);
    expect(ten.seen.length).toBe(10 * one.seen.length);
    expect(ten.bytes()).toBeLessThanOrEqual(10 * one.bytes() * 1.01);
  });

  it('draws a placeholder when a proof has no thumbnail and reports a real failure otherwise', async () => {
    const none = (async () => Promise.reject(Object.assign(new Error('no thumbnail'), { status: 404 }))) as Called;
    const down = (async () => Promise.reject(Object.assign(new Error('down'), { status: 500 }))) as Called;
    expect(await loadProofFile(none, '/b', { id: 'x' }, true)).toBe('none');
    expect(await loadProofFile(none, '/b', { id: 'x' }, false)).toBe('failed');
    expect(await loadProofFile(down, '/b', { id: 'x' }, true)).toBe('failed');
  });
});
