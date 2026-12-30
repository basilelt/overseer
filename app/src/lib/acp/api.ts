import { app } from '../state.svelte';
import { acpRoutes, type AcpApi } from './routes';

const memo = new WeakMap<object, AcpApi>();

export const acpApi = (): AcpApi | null => {
  const c = app.client;
  if (!c) return null;
  let a = memo.get(c);
  if (!a) memo.set(c, (a = acpRoutes(c)));
  return a;
};
