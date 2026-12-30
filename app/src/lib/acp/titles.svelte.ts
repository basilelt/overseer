import { SvelteMap } from 'svelte/reactivity';
import type { AcpApi } from './routes';
import type { AcpSession } from './types';

export const acpTitles = new SvelteMap<string, string>();

export function titleOf(s: Pick<AcpSession, 'title' | 'name' | 'agent'>): string {
  return s.title?.trim() || s.name || s.agent;
}

let titlesLoading = false;
let titlesAt = -Infinity;
export const TITLES_COOLDOWN_MS = 10_000;

export function ensureAcpTitles(api: (() => Pick<AcpApi, 'acpSessions'> | null) | null, now: () => number = Date.now) {
  const a = api?.();
  if (!a || titlesLoading || now() - titlesAt < TITLES_COOLDOWN_MS) return;
  titlesLoading = true;
  titlesAt = now();
  a.acpSessions()
    .then((list) => {
      for (const s of list) acpTitles.set(s.id, titleOf(s));
    })
    .catch(() => {})
    .finally(() => (titlesLoading = false));
}

export function resetAcpTitles() {
  acpTitles.clear();
  titlesAt = -Infinity;
  titlesLoading = false;
}
