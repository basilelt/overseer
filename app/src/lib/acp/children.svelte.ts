import type { AcpApi } from './routes';
import type { AcpSession } from './types';

export const acpKids = $state.raw<{ list: AcpSession[] }>({ list: [] });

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
      acpKids.list = list.filter((s) => s.parent);
    })
    .catch(() => {})
    .finally(() => (loading = false));
}

export function resetAcpKids() {
  acpKids.list = [];
  loading = false;
  at = -Infinity;
}
