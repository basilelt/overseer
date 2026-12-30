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
let trailing: ReturnType<typeof setTimeout> | undefined;

export function refreshAcpKids(api: (() => Pick<AcpApi, 'acpSessions'> | null) | null, now: () => number = Date.now): Promise<void> {
  const a = api?.();
  if (!a || loading) return Promise.resolve();
  const wait = KIDS_COOLDOWN_MS - (now() - at);
  if (wait > 0) {
    if (!trailing) {
      trailing = setTimeout(() => {
        trailing = undefined;
        void refreshAcpKids(api, now);
      }, wait);
    }
    return Promise.resolve();
  }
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
  clearTimeout(trailing);
  trailing = undefined;
  kids = [];
  loading = false;
  at = -Infinity;
}
