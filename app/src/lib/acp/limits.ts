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

export const MAX_STR = 20_000;
export const MAX_KEY = 100;
export const MAX_PATH = 4000;
export const PART_TEXT = 20_000;
export const CALL_BUDGET = 200_000;

function trim(v: unknown, depth: number): unknown {
  if (typeof v === 'string') return clip(v, MAX_STR);
  if (v === null || typeof v !== 'object') return v;
  if (depth > 4) return undefined;
  if (Array.isArray(v)) return v.slice(0, 200).map((x) => trim(x, depth + 1));
  const out: Record<string, unknown> = {};
  let n = 0;
  for (const k of Object.keys(v)) {
    if (k === '__proto__') continue;
    out[clip(k, MAX_KEY)] = trim((v as Record<string, unknown>)[k], depth + 1);
    if (++n >= 100) break;
  }
  return out;
}

export function capPayload(v: unknown): unknown {
  if (typeof v === 'string') return clip(v, MAX_PAYLOAD);
  return trim(v, 0);
}
