import type { AcpApi } from './routes';
import type { AcpSession } from './types';

let kids = $state.raw<AcpSession[]>([]);

export const acpKids = {
  get list(): AcpSession[] {
    return kids;
  },
};

export const KIDS_COOLDOWN_MS = 3_000;

let loading = false;
let at = -Infinity;

export function refreshAcpKids(api: (() => Pick<AcpApi, 'acpSessions'> | null) | null, now: () => number = Date.now): Promise<void> {
  const a = api?.();
  if (!a || loading || now() - at < KIDS_COOLDOWN_MS) return Promise.resolve();
  loading = true;
  at = now();
  return a
    .acpSessions()
    .then((list) => {
      kids = list.filter((s) => s.parent);
    })
    .catch(() => {})
    .finally(() => (loading = false));
}

export function resetAcpKids() {
  kids = [];
  loading = false;
  at = -Infinity;
}
