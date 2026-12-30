export function undoPatch<T extends object>(cur: T, prev: T, change: Partial<T>): T {
  const out = { ...cur };
  for (const k of Object.keys(change) as (keyof T)[]) if (cur[k] === change[k]) out[k] = prev[k];
  return out;
}
