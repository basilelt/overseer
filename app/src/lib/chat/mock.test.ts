import { describe, expect, it } from 'vitest';
import { api } from '../daemon/api';
import type { DaemonEvent } from '../types';
import { parsePrompt } from './prompt';
import { applyTail, applyUpdate, EMPTY_CHAT } from './store';
import { quietMock } from '../../test/quiet-mock';

describe('mock chat routes', () => {
  it('sends the latest plan even when its entry is outside the page', async () => {
    const a = api(quietMock());
    const full = await a.chat('ln_03', { limit: 500 });
    const idx = full.entries.map((e) => e.kind).lastIndexOf('todos');
    expect(idx).toBeGreaterThanOrEqual(0);
    const page = await a.chat('ln_03', { limit: 1 });
    expect(page.plan).toEqual(full.entries[idx].todos);
  });

  it('serves a tail, streams appended messages and answers prompts', async () => {
    const m = quietMock();
    const events: DaemonEvent[] = [];
    m.subscribe((e) => events.push(e));
    const a = api(m);
    let s = applyTail(EMPTY_CHAT, await a.chat('ln_03', { limit: 5 }));
    expect(s.entries).toHaveLength(5);
    expect(s.more).toBe(true);
    expect(s.model).toBe('claude-opus-4');
    const res = await a.broadcast({ text: 'thanks', lineIds: ['ln_03'], onlyIdle: true });
    expect(res.results[0].result).toBe('sent');
    const ev = events.find((e) => e.type === 'line.chat')!;
    expect(ev.data).toMatchObject({ lineId: 'ln_03' });
    s = applyUpdate(s, await a.chat('ln_03', { after: s.cursor }));
    expect(s.entries.at(-1)).toMatchObject({ kind: 'user', text: 'thanks' });
    const log = 'row\n'.repeat(12);
    await a.broadcast({ text: log, lineIds: ['ln_03'], onlyIdle: true });
    s = applyUpdate(s, await a.chat('ln_03', { after: s.cursor }));
    expect(s.entries.at(-1)).toMatchObject({ text: '[Pasted text #1 +12 lines]', pastes: [{ at: 0, lines: 12 }] });
    expect(parsePrompt((await a.screen('ln_01')).text, 'claude')?.options).toHaveLength(5);
    expect(parsePrompt((await a.screen('ln_02')).text, 'claude')?.options).toHaveLength(3);
    expect(await a.keys('ln_01', ['1'])).toEqual({ sent: 1 });
    expect(await a.keys('ln_01', ['down'], 'hello')).toEqual({ sent: 2 });
    expect((await a.commands('ln_01')).commands.length).toBeGreaterThan(0);
  });

  it('pages a sub-agent transcript', async () => {
    const a = api(quietMock());
    const page = await a.chat('ln_03', { limit: 200 });
    const card = page.entries.find((e) => e.tool?.agent?.state === 'running')!;
    const sub = await a.chat('ln_03', { limit: 200 }, card.tool!.agent!.agentId!);
    expect(sub.agentId).toBe(card.tool!.agent!.agentId);
    expect(sub.entries[0]).toMatchObject({ kind: 'user' });
    await expect(a.chat('ln_03', {}, 'missing')).rejects.toMatchObject({ status: 404 });
  });
});
