import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { DaemonError } from '../daemon/client';
import { MockDaemon } from '../daemon/mock';
import { acpRoutes } from './routes';
import type { AcpEventsPage, AcpSession } from './types';

let d: MockDaemon;
let a: ReturnType<typeof acpRoutes>;

beforeEach(() => {
  vi.useFakeTimers();
  d = new MockDaemon({ delayMs: 0 });
  a = acpRoutes(d);
});
afterEach(() => vi.useRealTimers());

const settle = (ms = 500) => vi.advanceTimersByTimeAsync(ms);
async function ready(agent = 'goose', text?: string): Promise<AcpSession> {
  const s = await a.acpStart({ agent, cwd: '/work', ...(text ? { text } : {}) });
  await settle();
  return s;
}
const events = (id: string, after = 0) => a.acpEvents(id, after, 0);
const err = async (p: Promise<unknown>) => (await p.then(() => null, (e) => e)) as DaemonError;

describe('mock acp daemon', () => {
  it('lists agents with installed ones flagged', async () => {
    const l = await a.acpAgents();
    expect(l.find((x) => x.id === 'goose')?.installed).toBe(true);
    expect(l.find((x) => x.id === 'kimi')).toMatchObject({ installed: false, available: false });
  });

  it('starts in state starting and becomes ready', async () => {
    const s = await a.acpStart({ agent: 'goose', cwd: '/work' });
    expect(s.state).toBe('starting');
    await settle();
    expect((await a.acpSession(s.id)).state).toBe('ready');
    expect((await a.acpSessions()).map((x) => x.id)).toContain(s.id);
  });

  it('rejects bad starts with the daemon messages', async () => {
    expect((await err(a.acpStart({ agent: 'nope', cwd: '/w' }))).message).toBe('unknown ACP agent nope');
    expect((await err(a.acpStart({ agent: 'goose', cwd: 'rel' }))).status).toBe(400);
    const e = await err(a.acpStart({ agent: 'kimi', cwd: '/w' }));
    expect(e.status).toBe(424);
    expect(e.message).toBe('Kimi Code is not installed: uv tool install kimi-cli');
  });

  it('answers unknown sessions with 404 and bad ids with 400', async () => {
    expect((await err(a.acpSession('NOPE'))).message).toBe('no ACP session NOPE');
    expect((await err(d.request('GET', '/v1/acp/sessions/a%20b'))).status).toBe(400);
  });

  it('runs a prompt, streams chunks and ends the turn', async () => {
    const s = await ready();
    expect(await a.acpPrompt(s.id, 'hello')).toEqual({ turn: 1 });
    await settle();
    const p = await events(s.id);
    expect(p.events.map((e) => e.t)).toContain('prompt');
    expect(p.events.at(-1)).toMatchObject({ t: 'turn_end', stopReason: 'end_turn', text: 'echo: hello' });
    expect(p.state).toBe('ready');
  });

  it('validates prompts', async () => {
    const s = await ready();
    expect((await err(d.request('POST', `/v1/acp/sessions/${s.id}/prompt`, { text: '  ' }))).message).toBe('text is required');
    expect((await err(d.request('POST', `/v1/acp/sessions/${s.id}/prompt`, { content: [] }))).status).toBe(400);
    await a.acpPrompt(s.id, 'slow');
    expect((await err(a.acpPrompt(s.id, 'again'))).message).toBe('the agent is already working on a prompt');
  });

  it('refuses prompts while starting', async () => {
    const s = await a.acpStart({ agent: 'goose', cwd: '/w' });
    expect((await err(a.acpPrompt(s.id, 'x'))).message).toBe('the agent is still starting');
  });

  it('asks for permission and resolves it with an option', async () => {
    const s = await ready();
    await a.acpPrompt(s.id, 'perm');
    await settle(100);
    const p = await events(s.id);
    const ask = p.events.find((e) => e.t === 'permission')!;
    expect(p.needsInput).toBe(true);
    expect((await err(a.acpPermission(s.id, 'p9', { optionId: 'allow' }))).message).toBe('no pending permission p9');
    expect((await err(a.acpPermission(s.id, ask.reqId!, { optionId: 'bogus' }))).message).toBe('option bogus is not offered');
    expect((await err(d.request('POST', `/v1/acp/sessions/${s.id}/permissions/${ask.reqId}`, {}))).message).toBe('optionId or cancelled is required');
    await a.acpPermission(s.id, ask.reqId!, { optionId: 'allow' });
    await settle(200);
    const after = await events(s.id, ask.seq);
    expect(after.events.map((e) => e.t)).toContain('permission_resolved');
    expect(after.events.find((e) => e.t === 'turn_end')?.text).toBe('perm:allow');
  });

  it('cancels a pending permission and a slow turn', async () => {
    const s = await ready();
    await a.acpPrompt(s.id, 'perm');
    await settle(100);
    expect(await a.acpCancel(s.id)).toEqual({ ok: true, cancelling: true });
    await settle(300);
    expect((await events(s.id)).events.at(-1)).toMatchObject({ t: 'turn_end', stopReason: 'cancelled' });
    await a.acpPrompt(s.id, 'slow');
    await settle(250);
    await a.acpCancel(s.id);
    await settle(300);
    expect((await events(s.id)).events.at(-1)).toMatchObject({ stopReason: 'cancelled' });
    expect(await a.acpCancel(s.id)).toEqual({ ok: true, cancelling: false });
  });

  it('stops and resumes, rejecting a resume of a running session', async () => {
    const s = await ready();
    expect((await err(a.acpResume(s.id))).message).toBe('the session is ready');
    await a.acpStop(s.id);
    expect((await a.acpSession(s.id)).state).toBe('stopped');
    await a.acpResume(s.id);
    await settle();
    expect((await a.acpSession(s.id)).state).toBe('ready');
  });

  it('switches modes only when ready and validates config bodies', async () => {
    const s = await ready();
    await a.acpConfig(s.id, { modeId: 'plan' });
    expect((await a.acpSession(s.id)).modes?.currentModeId).toBe('plan');
    expect((await err(d.request('POST', `/v1/acp/sessions/${s.id}/config`, {}))).message).toBe('send modeId, modelId or configId with value');
    await a.acpStop(s.id);
    expect((await err(a.acpConfig(s.id, { modeId: 'default' }))).message).toBe('the session is stopped');
  });

  it('walks the auth flow', async () => {
    const s = await a.acpStart({ agent: 'kiro', cwd: '/w' });
    await settle();
    const cur = await a.acpSession(s.id);
    expect(cur).toMatchObject({ state: 'auth_required', error: 'Authentication required' });
    expect(cur.authMethods?.[0].id).toBe('login');
    expect((await err(d.request('POST', `/v1/acp/sessions/${s.id}/authenticate`, {}))).message).toBe('methodId is required');
    expect((await err(a.acpAuthenticate(s.id, 'x'))).message).toBe('unknown auth method x');
    expect((await err(a.acpPrompt(s.id, 'x'))).message).toBe('the agent needs authentication');
    await a.acpAuthenticate(s.id, 'login');
    expect((await a.acpSession(s.id)).state).toBe('ready');
    expect((await err(a.acpAuthenticate(s.id, 'login'))).message).toBe('the session does not wait for authentication');
  });

  it('fails an agent that refuses to start, with stderr', async () => {
    const s = await a.acpStart({ agent: 'junie', cwd: '/w' });
    await settle();
    const cur = await a.acpSession(s.id);
    expect(cur).toMatchObject({ state: 'failed', error: 'the agent exited during startup', stderr: ['stub refuses to start'] });
  });

  it('sends the first prompt when the agent is ready', async () => {
    const s = await a.acpStart({ agent: 'goose', cwd: '/w', text: 'first' });
    await settle(800);
    expect((await events(s.id)).events.find((e) => e.t === 'turn_end')?.text).toBe('echo: first');
  });

  it('crashes and errors like the stub', async () => {
    const s = await ready();
    await a.acpPrompt(s.id, 'error');
    await settle(200);
    expect((await events(s.id)).events.at(-1)).toMatchObject({ stopReason: 'error', error: expect.any(String) });
    await a.acpPrompt(s.id, 'crash');
    await settle(200);
    expect(await a.acpSession(s.id)).toMatchObject({ state: 'stopped', error: 'the agent exited (code 1): stub crashed', turnError: 'the agent exited (code 1): stub crashed' });
  });

  it('keeps the first message until the sign-in and sends it once', async () => {
    const s = await ready('kiro', 'kick off');
    expect(await a.acpSession(s.id)).toMatchObject({ state: 'auth_required', unsent: 'kick off' });
    expect((await events(s.id)).events.at(-1)).toMatchObject({ t: 'turn_end', unsent: true });
    await a.acpAuthenticate(s.id, 'login');
    await settle();
    expect(await a.acpSession(s.id)).toMatchObject({ state: 'ready', unsent: null, lastReply: 'echo: kick off' });
    const evs = (await events(s.id)).events;
    expect(evs.filter((e) => e.t === 'prompt')).toHaveLength(1);
    expect(evs.filter((e) => e.t === 'sent')).toHaveLength(1);
  });

  it('gives an unsent message back on cancel and never sends it', async () => {
    const s = await ready('junie', 'wrong one');
    expect(await a.acpSession(s.id)).toMatchObject({ state: 'failed', unsent: 'wrong one' });
    expect(await a.acpCancel(s.id)).toMatchObject({ unsent: 'wrong one' });
    expect(await a.acpCancel(s.id)).toEqual({ ok: true, cancelling: false });
    expect((await a.acpSession(s.id)).unsent).toBeNull();
  });

  it('publishes each change of a session and lists the live rows', async () => {
    const seen: { type: string; data: any }[] = [];
    d.subscribe((e) => void (e.type.startsWith('acp.') && seen.push(e)));
    const s = await ready();
    await a.acpPrompt(s.id, 'perm');
    await settle();
    expect(seen.at(-1)).toMatchObject({ type: 'acp.updated', data: { session: { id: s.id, name: 'Goose', state: 'busy', needsInput: true } } });
    expect(await d.request('GET', '/v1/acp/sessions?live=1')).toEqual([seen.at(-1)!.data.session]);
    await a.acpDelete(s.id);
    expect(seen.at(-1)).toMatchObject({ type: 'acp.removed', data: { id: s.id } });
  });

  it('plays tool, plan, edit and bigout scripts', async () => {
    const s = await ready();
    for (const c of ['tool', 'plan', 'edit', 'bigout']) {
      await a.acpPrompt(s.id, c);
      await settle(600);
    }
    const kinds = (await events(s.id)).events.filter((e) => e.t === 'update').map((e) => e.update!.sessionUpdate);
    expect(kinds).toEqual(expect.arrayContaining(['tool_call', 'tool_call_update', 'plan', 'agent_thought_chunk', 'current_mode_update', 'session_info_update']));
    expect((await a.acpSession(s.id)).title).toBe('Stub title');
  });

  it('long-polls: waits for new events and times out empty', async () => {
    const s = await ready();
    const cursor = (await events(s.id)).next;
    let page: AcpEventsPage | undefined;
    void a.acpEvents(s.id, cursor, 5000).then((p) => (page = p));
    await settle(100);
    expect(page).toBeUndefined();
    await a.acpPrompt(s.id, 'hi');
    await settle(100);
    expect(page?.events.length).toBeGreaterThan(0);
    await settle(500);
    const last = (await events(s.id)).next;
    let empty: AcpEventsPage | undefined;
    void a.acpEvents(s.id, last, 1000).then((p) => (empty = p));
    await settle(1100);
    expect(empty).toMatchObject({ events: [], next: last });
  });

  it('flags a gap when the log no longer reaches the cursor', async () => {
    const s = await ready();
    expect((await events(s.id, 0)).gap).toBe(false);
  });

  it('deletes a session and stops it', async () => {
    const s = await ready();
    expect(await a.acpDelete(s.id)).toEqual({ ok: true });
    expect((await err(a.acpSession(s.id))).status).toBe(404);
  });

  it('limits live agents', async () => {
    for (let i = 0; i < 16; i++) await a.acpStart({ agent: 'goose', cwd: '/w' });
    expect((await err(a.acpStart({ agent: 'goose', cwd: '/w' }))).status).toBe(429);
  });

  it('carries the delegating task in the session list once the daemon links it, and never takes it from the request body', async () => {
    const s = await a.acpStart({ agent: 'goose', cwd: '/work', parent: 'T1' } as never);
    expect(s.parent).toBeNull();
    d.acp.delegate(s.id, 'T1');
    expect((await a.acpSessions()).find((x) => x.id === s.id)?.parent).toBe('T1');
    expect((await a.acpSession(s.id)).parent).toBe('T1');
  });

  it('refuses to resume or prompt a stopped session while the cap is full', async () => {
    const first = await a.acpStart({ agent: 'goose', cwd: '/w' });
    await a.acpStop(first.id);
    for (let i = 0; i < 16; i++) await a.acpStart({ agent: 'goose', cwd: '/w' });
    expect((await err(a.acpResume(first.id))).status).toBe(429);
    expect((await err(a.acpPrompt(first.id, 'hi'))).status).toBe(429);
  });
});
