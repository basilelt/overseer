import type { ConfigAsk, ReviewRequest } from './types';

export interface Asked {
  pr: ReviewRequest;
  autoApprove: boolean;
  host: string;
  stop?: () => void;
}

const KEY = 'overseer.reviewAsked';
const OPEN = 'overseer.reviewQuestions';
const DONE = 'overseer.reviewAnswered';
const KEEP_MS = 15 * 60_000;
type Kept<T> = [string, T & { at: number }];

function kept<T extends { pr: ReviewRequest }>(key: string): Kept<T>[] {
  try {
    const v = JSON.parse(sessionStorage.getItem(key) ?? '[]');
    return Array.isArray(v) ? v.filter((e) => typeof e?.[0] === 'string' && e[1]?.pr && Date.now() - e[1].at < KEEP_MS) : [];
  } catch {
    return [];
  }
}

function keep<T extends object>(key: string, all: [string, T][]) {
  try {
    sessionStorage.setItem(key, JSON.stringify(all.map(([id, v]) => [id, { ...v, at: Date.now() }])));
  } catch {
    return;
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
    keep(KEY, [...this].map(([id, { pr, autoApprove, host }]) => [id, { pr, autoApprove, host }]));
  }
}

export const asked = new AskedReviews();
for (const [id, a] of kept<Asked>(KEY)) asked.set(id, a);
export const idOf = (repo: string, number: number, host: string) => `${host} ${repo}#${number}`;

const idFor = (a: ConfigAsk) => idOf(a.pr.repo, a.pr.number, a.host);
let waiting = $state.raw<ConfigAsk[]>(kept<ConfigAsk>(OPEN).map(([, { at: _, ...ask }]) => ask));
type Answered = Pick<ConfigAsk, 'pr' | 'accept'>;
const answered = new Map<string, Answered>(kept<Answered>(DONE));
function hold(next: ConfigAsk[]) {
  waiting = next;
  keep(OPEN, next.map((a) => [idFor(a), a]));
}

export const review = {
  of: (host: string): ConfigAsk | null => waiting.find((a) => a.host === host) ?? null,
  ask(a: ConfigAsk) {
    const same = (w: ConfigAsk) => idFor(w) === idFor(a);
    hold(waiting.some(same) ? waiting.map((w) => (same(w) ? a : w)) : [...waiting, a]);
  },
  done(a: ConfigAsk) {
    answered.set(idFor(a), { pr: a.pr, accept: a.accept });
    keep(DONE, [...answered]);
    hold(waiting.filter((w) => idFor(w) !== idFor(a)));
  },
  clear() {
    answered.clear();
    keep(DONE, []);
    hold([]);
  },
};

export function askConfig(d: any, host: string): boolean {
  if (d?.code !== 'agent_config' || !Array.isArray(d.files) || typeof d.accept !== 'string') return false;
  const id = idOf(String(d.repo), Number(d.number), host);
  const from = asked.get(id);
  if (!from) return waiting.some((w) => idFor(w) === id) || answered.get(id)?.accept === d.accept;
  from.stop?.();
  asked.delete(id);
  review.ask({ pr: from.pr, autoApprove: from.autoApprove, files: d.files.map(String), partial: d.partial === true, runsProject: d.runsProject === true, accept: d.accept, host });
  return true;
}
