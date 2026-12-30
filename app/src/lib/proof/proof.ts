import type { Proof, ProofFile } from '../types';

export const dataUrl = (f: Pick<ProofFile, 'mime' | 'data'>) => `data:${f.mime};base64,${f.data}`;

export function seen(node: HTMLElement, fn: () => void) {
  if (typeof IntersectionObserver === 'undefined') {
    fn();
    return {};
  }
  const io = new IntersectionObserver((entries) => {
    if (!entries.some((e) => e.isIntersecting)) return;
    io.disconnect();
    fn();
  });
  io.observe(node);
  return { destroy: () => io.disconnect() };
}

export type Called = <T>(method: string, path: string) => Promise<T>;

export async function loadProofFile(call: Called, base: string, p: Pick<Proof, 'id'>, thumb: boolean): Promise<ProofFile | 'failed' | 'none'> {
  try {
    const got = await call<ProofFile & { none?: boolean }>('GET', `${base}/${encodeURIComponent(p.id)}${thumb ? '/thumb' : ''}`);
    return got.none ? 'none' : got;
  } catch {
    return 'failed';
  }
}
