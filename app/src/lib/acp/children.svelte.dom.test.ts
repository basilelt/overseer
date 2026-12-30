import { flushSync } from 'svelte';
import { afterEach, expect, it } from 'vitest';
import { acpKids, refreshAcpKids, resetAcpKids } from './children.svelte';

afterEach(resetAcpKids);

it('notifies readers when the list of delegated sessions changes', async () => {
  const seen: number[] = [];
  const stop = $effect.root(() => {
    $effect(() => {
      seen.push(acpKids.list.length);
    });
  });
  flushSync();
  await refreshAcpKids(() => ({ acpSessions: async () => [{ id: 'a', agent: 'codex', cwd: '/w', state: 'busy', parent: 'T1' }] }));
  flushSync();
  stop();
  expect(seen).toEqual([0, 1]);
});
