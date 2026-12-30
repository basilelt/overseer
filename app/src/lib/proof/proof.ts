import type { ProofFile } from '../types';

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
