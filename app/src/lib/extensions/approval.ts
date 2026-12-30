import type { app as state } from '../state.svelte';
import { extensions } from './extensions.svelte';
import { xt } from './strings';

const asked = new Set<string>();

export function askApproval(app: Pick<typeof state, 'notify' | 'open'>, host: string) {
  const fresh = extensions.list.filter((e) => e.needsApproval && !asked.has(`${host}/${e.id}`));
  if (!fresh.length) return;
  for (const e of fresh) asked.add(`${host}/${e.id}`);
  app.notify(xt('approvalNeeded', { name: fresh.map((e) => e.name).join(', ') }), 'info', { label: xt('review'), run: () => app.open('extensions') });
}
