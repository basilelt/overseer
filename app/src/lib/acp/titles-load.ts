import { acpTitles } from './titles.svelte';
import type { AcpSession } from './types';
import { acpApi } from './api';
import type { AcpApi } from './routes';

export function titleOf(s: Pick<AcpSession, 'title' | 'name' | 'agent'>): string {
  return s.title?.trim() || s.name || s.agent;
}

export function resetAcpTitles() {
  acpTitles.clear();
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

export function resetTitlesLoader() {
  titlesAt = -Infinity;
  titlesLoading = false;
}

export const loadAcpTitles = () => ensureAcpTitles(acpApi);
