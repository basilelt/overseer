import type { ConfigAsk, ReviewRequest } from './types';

export interface Asked {
  pr: ReviewRequest;
  autoApprove: boolean;
  host: string;
  stop?: () => void;
}

let waiting = $state.raw<ConfigAsk[]>([]);
const idFor = (a: ConfigAsk) => idOf(a.pr.repo, a.pr.number);
export const review = {
  get ask(): ConfigAsk | null {
    return waiting[0] ?? null;
  },
  set ask(a: ConfigAsk | null) {
    if (!a) waiting = waiting.slice(1);
    else if (waiting.some((w) => idFor(w) === idFor(a))) waiting = waiting.map((w) => (idFor(w) === idFor(a) ? a : w));
    else waiting = [...waiting, a];
  },
};

const KEY = 'overseer.reviewAsked';
const KEEP_MS = 15 * 60_000;
type Kept = [string, Asked & { at: number }];

function kept(): Kept[] {
  try {
    const v = JSON.parse(sessionStorage.getItem(KEY) ?? '[]');
    return Array.isArray(v) ? v.filter((e) => typeof e?.[0] === 'string' && e[1]?.pr && Date.now() - e[1].at < KEEP_MS) : [];
  } catch {
    return [];
  }
}

class AskedReviews extends Map<string, Asked> {
  override set(id: string, a: Asked): this {
    super.set(id, a);
    this.keep();
    return this;
  }
  override delete(id: string): boolean {
    const had = super.delete(id);
    if (had) this.keep();
    return had;
  }
  private keep() {
    try {
      sessionStorage.setItem(KEY, JSON.stringify([...this].map(([id, { pr, autoApprove, host }]) => [id, { pr, autoApprove, host, at: Date.now() }])));
    } catch {
      return;
    }
  }
}

export const asked = new AskedReviews();
for (const [id, a] of kept()) asked.set(id, a);
export const idOf = (repo: string, number: number) => `${repo}#${number}`;

export function askConfig(d: any, host: string): boolean {
  if (d?.code !== 'agent_config' || !Array.isArray(d.files) || typeof d.accept !== 'string') return false;
  const id = idOf(String(d.repo), Number(d.number));
  const from = asked.get(id);
  if (from && from.host !== host) return false;
  if (!from) return waiting.some((w) => idFor(w) === id);
  from.stop?.();
  asked.delete(id);
  review.ask = { pr: from.pr, autoApprove: from.autoApprove, files: d.files.map(String), accept: d.accept, host };
  return true;
}
