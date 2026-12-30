export const MAX_PLAN = 200;
export const MAX_PLAN_TEXT = 500;
export const MAX_TEXT = 200_000;
export const MAX_PAYLOAD = 100_000;
export const MAX_PARTS = 50;
export const MAX_LOCATIONS = 20;
export const MAX_BLOCKS = 4000;
export const KEEP_BLOCKS = 3000;
export const MAX_AGENTS = 200;

export const isObj = (v: unknown): v is Record<string, unknown> => typeof v === 'object' && v !== null && !Array.isArray(v);

export const clip = (s: string, n: number): string => (s.length > n ? s.slice(0, n) : s);

export function capPayload(v: unknown): unknown {
  if (typeof v === 'string') return clip(v, MAX_PAYLOAD);
  if (v === null || typeof v !== 'object') return v;
  try {
    const s = JSON.stringify(v);
    return s !== undefined && s.length > MAX_PAYLOAD ? clip(s, MAX_PAYLOAD) : v;
  } catch {
    return '[unserializable]';
  }
}
