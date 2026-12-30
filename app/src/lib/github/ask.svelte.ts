import type { ConfigAsk, ReviewRequest } from './types';

export interface Asked {
  pr: ReviewRequest;
  autoApprove: boolean;
  stop?: () => void;
}

export const review = $state<{ ask: ConfigAsk | null }>({ ask: null });
export const asked = new Map<string, Asked>();
export const idOf = (repo: string, number: number) => `${repo}#${number}`;

export function askConfig(d: any): boolean {
  if (d?.code !== 'agent_config' || !Array.isArray(d.files) || typeof d.head !== 'string') return false;
  const id = idOf(String(d.repo), Number(d.number));
  const from = asked.get(id);
  if (!from) return !!review.ask && idOf(review.ask.pr.repo, review.ask.pr.number) === id;
  from.stop?.();
  asked.delete(id);
  review.ask = { pr: from.pr, autoApprove: from.autoApprove, files: d.files.map(String), head: d.head };
  return true;
}
