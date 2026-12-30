import { SvelteMap } from 'svelte/reactivity';
import type { AcpSession } from './types';

export const acpTitles = new SvelteMap<string, string>();

export function titleOf(s: Pick<AcpSession, 'title' | 'name' | 'agent'>): string {
  return s.title?.trim() || s.name || s.agent;
}

export function resetAcpTitles() {
  acpTitles.clear();
}
