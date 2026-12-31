import { afterEach, describe, expect, it, vi } from 'vitest';
import type { ConnState, SavedHost } from '../types';
import { text, utf8 } from './bytes';
import { PROBE_MS, SETUP_MS, STEADY_MS, UP_WAIT_MS, WebDaemon, wakeable, describeSshError, pinId, type WebDeps } from './daemon';
import { FAKE_HOST_KEY, fakeSsh, type FakeProxy, type FakeSshOptions, type Handler, type ServerWs } from './mock-server';
import { BINARY, TEXT } from './wsframe';
import { memoryKV } from './store';
import { SshError } from './ssh/errors';
import type { RawTransport, SshSession } from './ssh/types';

const HOST: SavedHost = { id: 'h1', label: 'Box', host: 'box.lan', port: 22, user: 'me', auth: 'key', rememberPassword: false, relay: 'wss://relay.example.com/ssh' };
const T = { kind: 'direct' as const, host: 'h1', label: 'Box' };
const flush = () => new Promise((r) => setTimeout(r, 0));
const transport = (): RawTransport => ({ write: () => {}, onData: null, onClose: null, close: () => {} });
const json = (v: unknown, status = 200) => ({ status, headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(v) });
const base: Handler = (req) => (req.path === '/v1/version' ? json({ version: '0.40.5', protocol: 1 }) : undefined);

function rig(handler: Handler, ssh: Partial<FakeSshOptions> = {}, over: Partial<WebDeps> = {}) {
  const relays: string[] = [];
  const sessions: SshSession[] = [];
  const proxies: FakeProxy[] = [];
  const deps: WebDeps = {
    kv: memoryKV(),
    relay: async (url) => (relays.push(url), transport()),
    ssh: fakeSsh({ handler, onSession: (s) => sessions.push(s), onProxy: (p) => proxies.push(p), ...ssh }),
    sleep: () => new Promise((r) => setTimeout(r, 0)),
    visible: () => true,
    online: () => true,
    phone: () => false,
    ...over,
  };
  const d = new WebDaemon(deps);
  const states: ConnState[] = [];
  const connect = async (host: SavedHost = HOST, to: WebDaemon = d) => {
    await to.saveHost(host);
    return to.connect(T, (s) => {
      states.push(s);
      if (s.prompt) void to.answerPrompt(s.prompt.id, 'yes');
    });
  };
  return { d, deps, states, relays, sessions, proxies, connect };
}

afterEach(() => vi.useRealTimers());

describe('connect', () => {
  it('goes through the phases and ends connected with the daemon version', async () => {
    const r = rig(base);
    await r.connect();
    const phases = r.states.map((s) => s.phase);
    expect(phases[0]).toBe('connecting');
    expect(phases.slice(-3)).toEqual(['checking', 'starting', 'connected']);
    expect(r.states.at(-1)?.version).toBe('0.40.5');
    expect(r.relays).toEqual(['wss://relay.example.com/ssh?to=box.lan%3A22']);
    await r.d.disconnect();
  });

  it('asks to trust an unknown host key once and remembers the answer', async () => {
    const r = rig(base);
    await r.connect();
    const prompt = r.states.find((s) => s.prompt)!.prompt!;
    expect(prompt).toMatchObject({ kind: 'hostkey', fingerprint: FAKE_HOST_KEY.fingerprint, host: 'box.lan:22' });
    await r.d.disconnect();
    r.states.length = 0;
    await r.d.connect(T, (s) => r.states.push(s));
    expect(r.states.some((s) => s.prompt)).toBe(false);
    await r.d.disconnect();
  });

  it('stops when the user does not trust the host key', async () => {
    const r = rig(base);
    await r.d.saveHost(HOST);
    const states: ConnState[] = [];
    await expect(r.d.connect(T, (s) => (states.push(s), s.prompt && void r.d.answerPrompt(s.prompt.id, null)))).rejects.toThrow('was not accepted');
    expect(states.at(-1)).toMatchObject({ phase: 'error', errorCode: 'hostKeyDeclined' });
  });

  it('refuses a changed host key with the OpenSSH warning', async () => {
    const r = rig(base);
    await r.connect();
    await r.d.disconnect();
    const d = new WebDaemon({ ...r.deps, ssh: fakeSsh({ handler: base, hostKey: { ...FAKE_HOST_KEY, fingerprint: 'SHA256:other' } }) });
    const seen: ConnState[] = [];
    await expect(d.connect(T, (s) => seen.push(s))).rejects.toThrow('HOST IDENTIFICATION HAS CHANGED');
    expect(seen.at(-1)).toMatchObject({ phase: 'error', errorCode: 'hostKeyChanged' });
  });

  it('keeps trusting the same key behind another relay without asking', async () => {
    const r = rig(base);
    await r.connect();
    await r.d.disconnect();
    r.states.length = 0;
    await r.connect({ ...HOST, relay: 'wss://new.example.com/ssh' });
    expect(r.states.some((s) => s.prompt)).toBe(false);
    await r.d.disconnect();
    r.states.length = 0;
    await r.connect();
    expect(r.states.some((s) => s.prompt)).toBe(false);
    await r.d.disconnect();
  });

  it('warns when the same address presents another key behind another relay, and lets the user decide', async () => {
    const r = rig(base);
    await r.connect();
    await r.d.disconnect();
    const d = new WebDaemon({ ...r.deps, ssh: fakeSsh({ handler: base, hostKey: { ...FAKE_HOST_KEY, fingerprint: 'SHA256:other' } }) });
    await d.saveHost({ ...HOST, relay: 'wss://new.example.com/ssh' });
    const warnings: (string | undefined)[] = [];
    await d.connect(T, (s) => {
      if (!s.prompt) return;
      warnings.push(s.prompt.warning);
      void d.answerPrompt(s.prompt.id, 'yes');
    });
    expect(warnings).toHaveLength(1);
    expect(warnings[0]).toContain('relay.example.com');
    expect(warnings[0]).toContain(FAKE_HOST_KEY.fingerprint);
    await d.disconnect();
    await d.saveHost(HOST);
    await expect(d.connect(T, () => {})).rejects.toThrow('HOST IDENTIFICATION HAS CHANGED');
  });

  it('forgets a host key so the next connection asks again', async () => {
    const r = rig(base);
    await r.connect();
    await r.d.disconnect();
    await r.d.forgetHostKey('h1');
    await r.d.forgetHostKey('missing');
    r.states.length = 0;
    await r.connect();
    expect(r.states.some((s) => s.prompt)).toBe(true);
    await r.d.disconnect();
  });

  it('says the server does not know the key when authentication fails', async () => {
    const r = rig(base, { authFails: true });
    await expect(r.connect()).rejects.toThrow("did not accept this device's key");
  });

  it('emits a stable error code next to the text on a failed connect', async () => {
    const codes = async (r: ReturnType<typeof rig>) => {
      await r.connect().catch(() => {});
      return r.states.filter((s) => s.phase === 'error').map((s) => s.errorCode);
    };
    expect(await codes(rig(base, { authFails: true }))).toEqual(['deviceKey']);
    expect(await codes(rig(base, { version: null }))).toEqual(['notInstalled']);
    expect(await codes(rig(base, { hello: 'SB:HELLO x\n' }))).toEqual(['badAnswer']);
    const noRelay = rig(base);
    await noRelay.d.saveHost({ ...HOST, relay: '' });
    await noRelay.d.connect(T, (s) => noRelay.states.push(s)).catch(() => {});
    expect(noRelay.states.at(-1)).toMatchObject({ phase: 'error', errorCode: 'noRelay' });
  });

  it('reports a server without the overseer program', async () => {
    await expect(rig(base, { version: null }).connect()).rejects.toThrow('not installed on this host');
  });

  it('reports an error line and an unexpected line from the bootstrap', async () => {
    await expect(rig(base, { hello: 'SB:ERROR the daemon did not start\n' }).connect()).rejects.toThrow('did not start');
    await expect(rig(base, { hello: 'SB:HELLO x\n' }).connect()).rejects.toThrow('Unexpected answer');
  });

  it('asks for a relay address when the host has none, and reports an unreachable relay', async () => {
    await expect(rig(base).connect({ ...HOST, relay: '' })).rejects.toThrow('relay');
    const r = rig(base, {}, { relay: async () => Promise.reject(new Error('could not reach the relay')) });
    await expect(r.connect()).rejects.toThrow('could not reach the relay');
  });

  it('rejects an unknown server id', async () => {
    await expect(rig(base).d.connect({ kind: 'direct', host: 'nope', label: '' }, () => {})).rejects.toThrow('Unknown server');
  });
});

describe('pinId', () => {
  it('keeps servers behind different relays apart', () => {
    expect(pinId({ host: '127.0.0.1', port: 22, relay: 'wss://a.example.com/ssh' })).toBe('a.example.com/127.0.0.1:22');
    expect(pinId({ host: '127.0.0.1', port: 22, relay: 'wss://b.example.com:8443/ssh' })).toBe('b.example.com:8443/127.0.0.1:22');
    expect(pinId({ host: 'h', port: 2222 })).toBe('h:2222');
    expect(pinId({ host: 'h', port: 22, relay: 'not a url' })).toBe('h:22');
  });
});

describe('a setup that stalls', () => {
  it('gives up after the setup deadline and closes what it opened', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] });
    const closed = vi.fn();
    const r = rig(base, {}, { relay: async () => ({ ...transport(), close: closed }), ssh: () => new Promise(() => {}) });
    await r.d.saveHost(HOST);
    await r.d.deviceKey();
    const p = r.d.connect(T, () => {}).catch((e: Error) => e);
    await vi.advanceTimersByTimeAsync(SETUP_MS + 1);
    expect(await p).toMatchObject({ message: 'box.lan did not answer in time' });
    expect(closed).toHaveBeenCalled();
  });

  it('does not count the time the user takes to read the host key prompt', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] });
    const r = rig(base);
    await r.d.saveHost(HOST);
    await r.d.deviceKey();
    let id = 0;
    const p = r.d.connect(T, (s) => s.prompt && (id = s.prompt.id));
    await vi.advanceTimersByTimeAsync(SETUP_MS * 2 + 1);
    expect(id).toBeGreaterThan(0);
    await r.d.answerPrompt(id, 'yes');
    await vi.advanceTimersByTimeAsync(10);
    await p;
    await r.d.disconnect();
  });
});

describe('a slow answer to the host key prompt', () => {
  it('leaves the rest of the setup its full time', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout', 'performance'] });
    const r = rig(base);
    const ssh = r.deps.ssh;
    r.deps.ssh = async (t, o) => {
      const s = await ssh(t, o);
      await new Promise((ok) => setTimeout(ok, SETUP_MS / 2));
      return s;
    };
    await r.d.saveHost(HOST);
    await r.d.deviceKey();
    let id = 0;
    const p = r.d.connect(T, (s) => s.prompt && (id = s.prompt.id)).then(() => 'connected', (e: Error) => e.message);
    await vi.advanceTimersByTimeAsync(SETUP_MS - 100);
    await r.d.answerPrompt(id, 'yes');
    await vi.advanceTimersByTimeAsync(SETUP_MS / 2 + 100);
    expect(await p).toBe('connected');
    await r.d.disconnect();
  });
});

describe('describeSshError', () => {
  it('marks authentication and host key failures as final and others as retryable', () => {
    expect(describeSshError(HOST, new SshError('auth', 'publickey'))).toMatchObject({ fatal: true });
    expect(describeSshError(HOST, new SshError('host-key', 'changed'))).toMatchObject({ fatal: true, code: 'hostKeyDeclined' });
    expect(describeSshError(HOST, new Error('reset'))).toEqual({ message: 'reset', fatal: false, code: undefined });
  });

  it.each([
    ['auth', 'deviceKey', true],
    ['host-key', 'hostKeyDeclined', true],
    ['protocol', 'sshProtocol', false],
    ['closed', 'sshClosed', false],
    ['unsupported', 'sshUnsupported', false],
    ['channel', 'sshChannel', false],
  ] as const)('gives the %s failure the stable code %s, fatal %s', (ssh, code, fatal) => {
    const r = describeSshError(HOST, new SshError(ssh, 'because'));
    expect(r).toMatchObject({ code, fatal });
    expect(r.message).toContain('because');
    expect(r.message).not.toMatch(/\{\w+\}|webssh\.err/);
  });
});

describe('request', () => {
  it('sends JSON bodies and parses JSON answers', async () => {
    const seen: string[] = [];
    const r = rig((req) => (req.path === '/v1/tasks' ? (seen.push(`${req.headers.get('content-type')} ${text(req.body)}`), json({ id: 't1' }, 201)) : base(req)));
    await r.connect();
    expect(await r.d.request('POST', '/v1/tasks', { title: 'x' })).toEqual({ id: 't1' });
    expect(seen).toEqual(['application/json {"title":"x"}']);
    await r.d.disconnect();
  });

  it('throws a DaemonError with status and message, and handles empty and text answers', async () => {
    const r = rig((req) => (req.path === '/v1/bad' ? json({ error: 'nope' }, 400) : req.path === '/v1/raw' ? { status: 500, body: 'oops' } : req.path === '/v1/empty' ? { status: 204 } : req.path === '/v1/text' ? { body: 'plain' } : base(req)));
    await r.connect();
    await expect(r.d.request('GET', '/v1/bad')).rejects.toMatchObject({ status: 400, message: 'nope' });
    await expect(r.d.request('GET', '/v1/raw')).rejects.toMatchObject({ status: 500, message: 'HTTP 500' });
    expect(await r.d.request('DELETE', '/v1/empty')).toBeNull();
    expect(await r.d.request('GET', '/v1/text')).toBe('plain');
    await r.d.disconnect();
  });

  it('fails with status 0 when it is not connected', async () => {
    await expect(rig(base).d.request('GET', '/v1/version')).rejects.toMatchObject({ status: 0, message: 'Not connected' });
  });

  it('fetches bytes and reports daemon errors', async () => {
    const r = rig((req) => (req.path.endsWith('ok') ? { body: Uint8Array.of(1, 2, 3) } : req.path.startsWith('/v1/file') ? json({ error: 'no file' }, 404) : base(req)));
    await r.connect();
    expect([...new Uint8Array(await r.d.fetchBytes('/v1/file?path=ok'))]).toEqual([1, 2, 3]);
    await expect(r.d.fetchBytes('/v1/file?path=x')).rejects.toMatchObject({ status: 404, message: 'no file' });
    await r.d.disconnect();
  });
});

describe('events', () => {
  it('delivers events, then resumes after a reconnect with the last id', async () => {
    const pushes: ((b: string) => void)[] = [];
    const ids: (string | undefined)[] = [];
    const r = rig((req) => (req.path === '/v1/events' ? (ids.push(req.headers.get('last-event-id')), { keep: (p) => pushes.push(p) }) : base(req)));
    await r.connect();
    const got: string[] = [];
    const stop = r.d.subscribe((e) => got.push(String(e.type)));
    await vi.waitFor(() => expect(pushes.length).toBe(1));
    pushes[0]('id: 7\ndata: {"type":"line.updated"}\n\n');
    await vi.waitFor(() => expect(got).toEqual(['line.updated']));
    r.sessions.at(-1)!.close();
    await vi.waitFor(() => expect(ids.length).toBe(2));
    expect(ids).toEqual([undefined, '7']);
    stop();
    await r.d.disconnect();
  });

  it('hands bursts to the batch callback and stops after unsubscribe', async () => {
    let push!: (b: string) => void;
    const r = rig((req) => (req.path === '/v1/events' ? { keep: (p) => (push = p) } : base(req)));
    await r.connect();
    let total = 0;
    const stop = r.d.subscribe(() => {}, (b) => (total += b.length));
    await vi.waitFor(() => expect(push).toBeTruthy());
    for (let i = 0; i < 4; i++) push('data: {"type":"b"}\n\n');
    await vi.waitFor(() => expect(total).toBe(4));
    stop();
    push('data: {"type":"b"}\n\n');
    await flush();
    expect(total).toBe(4);
    await r.d.disconnect();
  });
});

describe('terminals', () => {
  function termRig(over: Partial<WebDeps> = {}) {
    const frames: [number, string][] = [];
    let ws!: ServerWs;
    const r = rig(
      (req) =>
        req.path === '/v1/terms/t1/io'
          ? { upgrade: (w) => ((ws = w), (w.onMessage = (op, d) => frames.push([op, text(d)])), w.send(utf8('prompt$ '))), replay: 8 }
          : req.path.startsWith('/v1/terms/') ? json({ error: 'term not found' }, 404) : base(req),
      {},
      over,
    );
    return { r, frames, server: () => ws };
  }

  it('attaches, reads output, writes input and resizes naming the client kind', async () => {
    const { r, frames, server } = termRig();
    await r.connect();
    const out: string[] = [];
    const io = await r.d.attachTerm('t1', (b) => out.push(text(b)), undefined, (n) => out.push(`replay ${n}`));
    await vi.waitFor(() => expect(out).toEqual(['replay 8', 'prompt$ ']));
    io.write('ls\r');
    io.resize(100, 30);
    io.resize(100, 30, { width: 9, height: 18 });
    await vi.waitFor(() => expect(frames).toHaveLength(3));
    expect(frames).toEqual([[BINARY, 'ls\r'], [TEXT, '{"resize":{"cols":100,"rows":30},"client":"desktop"}'], [TEXT, '{"resize":{"cols":100,"rows":30,"cellWidth":9,"cellHeight":18},"client":"desktop"}']]);
    server().send(utf8('more'));
    await vi.waitFor(() => expect(out.at(-1)).toBe('more'));
    io.close();
    await r.d.disconnect();
  });

  it('names a phone-sized browser as a phone', async () => {
    const { r, frames } = termRig({ phone: () => true });
    await r.connect();
    (await r.d.attachTerm('t1', () => {})).resize(80, 24);
    await vi.waitFor(() => expect(frames[0]?.[1]).toContain('"client":"phone"'));
    await r.d.disconnect();
  });

  it('batches output in the background and flushes on foreground', async () => {
    const { r, server } = termRig();
    await r.connect();
    const out: string[] = [];
    const io = await r.d.attachTerm('t1', (b) => out.push(text(b)));
    await vi.waitFor(() => expect(out).toHaveLength(1));
    io.background!(true);
    server().send(utf8('a'));
    server().send(utf8('b'));
    await flush();
    expect(out).toHaveLength(1);
    await vi.waitFor(() => expect(out.at(-1)).toBe('ab'));
    server().send(utf8('c'));
    await flush();
    io.background!(false);
    expect(out.at(-1)).toBe('c');
    io.close();
    await r.d.disconnect();
  });

  it('tells the app when the daemon closes the terminal, not when the app does', async () => {
    const { r, server } = termRig();
    await r.connect();
    const closed = vi.fn();
    await r.d.attachTerm('t1', () => {}, closed);
    server().close();
    await vi.waitFor(() => expect(closed).toHaveBeenCalledTimes(1));
    const quiet = vi.fn();
    (await r.d.attachTerm('t1', () => {}, quiet)).close();
    await flush();
    expect(quiet).not.toHaveBeenCalled();
    await r.d.disconnect();
  });

  it('reports a missing terminal as 404 and closes terminals when the link drops', async () => {
    const { r } = termRig();
    await r.connect();
    await expect(r.d.attachTerm('gone', () => {})).rejects.toMatchObject({ status: 404 });
    const closed = vi.fn();
    await r.d.attachTerm('t1', () => {}, closed);
    r.sessions.at(-1)!.close();
    await vi.waitFor(() => expect(closed).toHaveBeenCalled());
    await r.d.disconnect();
  });
});

describe('reconnecting', () => {
  it('reports reconnecting and ends connected, with requests working again', async () => {
    const r = rig(base);
    await r.connect();
    const first = r.sessions.length;
    r.states.length = 0;
    r.sessions.at(-1)!.close();
    await vi.waitFor(() => expect(r.states.at(-1)?.phase).toBe('connected'));
    expect(r.states[0]).toMatchObject({ phase: 'reconnecting', attempt: 1 });
    expect(r.states.filter((x) => x.phase === 'connecting')).toEqual([]);
    expect(r.sessions.length).toBe(first + 1);
    expect(await r.d.request('GET', '/v1/version')).toMatchObject({ version: '0.40.5' });
    await r.d.disconnect();
  });

  it('keeps retrying while the network is down', async () => {
    let down = 0;
    const r = rig(base, {}, { relay: async () => (down-- > 0 ? Promise.reject(new Error('offline')) : transport()) });
    await r.connect();
    down = 2;
    r.sessions.at(-1)!.close();
    await expect(r.d.request('GET', '/v1/version')).resolves.toMatchObject({ version: '0.40.5' });
    await r.d.disconnect();
  });

  it('ends in an error state when the key stops being accepted', async () => {
    let auth = false;
    const r = rig(base);
    const ssh = r.deps.ssh;
    const d = new WebDaemon({ ...r.deps, ssh: async (t, o) => (auth ? Promise.reject(new SshError('auth', 'publickey')) : ssh(t, o)) });
    const states: ConnState[] = [];
    await r.connect(HOST, d);
    await d.disconnect();
    await d.connect(T, (s) => states.push(s));
    auth = true;
    r.sessions.at(-1)!.close();
    await vi.waitFor(() => expect(states.at(-1)?.phase).toBe('error'));
    await expect(d.request('GET', '/v1/version')).rejects.toThrow('Not connected');
    await d.disconnect();
  });

  it('fails a request with status 0 when the server stays unreachable', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] });
    const r = rig(base, {}, { relay: async () => Promise.reject(new Error('offline')) });
    (r.d as unknown as { target: unknown }).target = T;
    const p = r.d.request('GET', '/v1/version').catch((e: unknown) => e);
    await vi.advanceTimersByTimeAsync(UP_WAIT_MS + 1);
    expect(await p).toMatchObject({ status: 0, message: 'The server is not reachable' });
  });

  it('replaces a link whose proxy cannot reach the daemon, so the bootstrap starts it again', async () => {
    const r = rig(base);
    await r.connect();
    const first = r.sessions.length;
    r.proxies[0].refuseOpen = true;
    await expect(r.d.request('GET', '/v1/version')).rejects.toMatchObject({ status: 0, message: 'cannot reach the daemon' });
    await vi.waitFor(() => expect(r.sessions.length).toBe(first + 1));
    await vi.waitFor(() => expect(r.states.at(-1)?.phase).toBe('connected'));
    expect(await r.d.request('GET', '/v1/version')).toMatchObject({ version: '0.40.5' });
    await r.d.disconnect();
  });

  it('wake probes a live link and replaces a silent one', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] });
    const r = rig(base);
    await r.connect();
    await r.d.wake();
    r.proxies[0].answerPings = false;
    const first = r.sessions.length;
    const waking = r.d.wake();
    await vi.advanceTimersByTimeAsync(6000);
    await waking;
    await vi.waitFor(() => expect(r.sessions.length).toBe(first + 1));
    await r.d.disconnect();
  });

  it('wake does nothing when never connected and nudges a pending reconnect otherwise', async () => {
    const r = rig(base);
    await r.d.wake();
    await r.connect();
    r.sessions.at(-1)!.close();
    await r.d.wake();
    await r.d.disconnect();
  });
});

describe('a reconnect that survives', () => {
  const phases = (r: { states: ConnState[] }) => r.states.map((s) => s.phase);
  const settle = async (n = 20) => {
    for (let i = 0; i < n; i++) await flush();
  };

  it('goes from reconnecting straight to connected, so the app reloads the board', async () => {
    const r = rig(base);
    await r.connect();
    r.states.length = 0;
    r.sessions.at(-1)!.close();
    await vi.waitFor(() => expect(r.states.at(-1)?.phase).toBe('connected'));
    expect(phases(r)).toEqual(['reconnecting', 'connected']);
    await r.d.disconnect();
  });

  it.each([
    ['closes before the server answered', 'hello'],
    ['closes before the daemon banner', 'banner'],
    ['answers with an error line', 'error'],
    ['answers with garbage', 'garbage'],
  ])('tries again when the next connection %s', async (_name, how) => {
    let bad = 0;
    const r = rig(base);
    const ssh = r.deps.ssh;
    const d = new WebDaemon({
      ...r.deps,
      ssh: async (t, o) => {
        const s = await ssh(t, o);
        if (bad <= 0) return s;
        bad--;
        return {
          ...s,
          async exec() {
            const ch = { onData: null, onClose: null, onStderr: null, onEof: null, sendEof() {}, close() {}, write: async () => void (how === 'banner' && ch.onClose?.()) } as unknown as Awaited<ReturnType<SshSession['exec']>>;
            setTimeout(() => {
              if (how === 'hello') ch.onClose?.();
              else ch.onData?.(utf8(how === 'error' ? 'SB:ERROR the daemon did not start\n' : how === 'garbage' ? 'SB:HELLO x\n' : 'SB:HELLO Linux x86_64 0.40.5\n'));
            }, 0);
            return ch;
          },
        };
      },
    });
    await r.connect(HOST, d);
    r.states.length = 0;
    bad = 2;
    r.sessions.at(-1)!.close();
    await vi.waitFor(() => expect(r.states.at(-1)?.phase).toBe('connected'));
    expect(phases(r)).toEqual(['reconnecting', 'reconnecting', 'reconnecting', 'connected']);
    expect(await d.request('GET', '/v1/version')).toMatchObject({ version: '0.40.5' });
    await d.disconnect();
  });

  it('notices a link that died before it was taken over', async () => {
    let kill = true;
    const r = rig(base, { onProxy: (p) => kill && ((kill = false), (p as unknown as { ch: { close(): void } }).ch.close()) });
    void r.connect().catch(() => {});
    await vi.waitFor(() => expect(r.sessions.length).toBe(2));
    expect(await r.d.request('GET', '/v1/version')).toMatchObject({ version: '0.40.5' });
    await r.d.disconnect();
  });

  it('says connected only once events flow again, so the reload misses nothing', async () => {
    let hold = false;
    const r = rig(base);
    const streams: string[] = [];
    const deps = { ...r.deps, ssh: fakeSsh({ handler: (req) => (req.path === '/v1/events' ? (streams.push(req.headers.get('last-event-id') ?? ''), hold ? undefined : { keep: () => {} }) : base(req)), onSession: (s) => r.sessions.push(s) }) };
    const d = new WebDaemon(deps);
    await r.connect(HOST, d);
    const stop = d.subscribe(() => {});
    await vi.waitFor(() => expect(streams.length).toBe(1));
    r.states.length = 0;
    hold = true;
    r.sessions.at(-1)!.close();
    await vi.waitFor(() => expect(streams.length).toBeGreaterThan(2));
    expect(phases(r)).not.toContain('connected');
    hold = false;
    await vi.waitFor(() => expect(r.states.at(-1)?.phase).toBe('connected'));
    stop();
    await d.disconnect();
  });

  it('reports a lost event stream on a live link and reloads once it is back', async () => {
    const ends: (() => void)[] = [];
    const r = rig((req) => (req.path === '/v1/events' ? { keep: (p, end) => (p(': hi\n\n'), ends.push(end)) } : base(req)));
    await r.connect();
    const stop = r.d.subscribe(() => {});
    await vi.waitFor(() => expect(ends.length).toBe(1));
    await settle();
    r.states.length = 0;
    ends[0]();
    await vi.waitFor(() => expect(ends.length).toBe(2));
    await vi.waitFor(() => expect(phases(r)).toEqual(['reconnecting', 'connected']));
    expect(r.sessions.length).toBe(1);
    stop();
    await r.d.disconnect();
  });

  it('keeps a healthy link when two wake-ups come close together', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] });
    const r = rig(base);
    await r.connect();
    const both = [r.d.wake(), r.d.wake()];
    await vi.advanceTimersByTimeAsync(6000);
    await Promise.all(both);
    await vi.advanceTimersByTimeAsync(100);
    expect(r.sessions.length).toBe(1);
    expect(r.states.at(-1)?.phase).toBe('connected');
    await r.d.disconnect();
  });

  it('reopens the event stream as soon as a long outage ends', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] });
    let down = false;
    let streams = 0;
    const r = rig((req) => (req.path === '/v1/events' ? (streams++, { keep: () => {} }) : base(req)), {}, { sleep: wakeable, visible: () => true, online: () => true });
    const d = new WebDaemon({ ...r.deps, relay: async () => (down ? Promise.reject(new Error('offline')) : transport()), ssh: fakeSsh({ handler: (req) => (req.path === '/v1/events' ? (streams++, { keep: () => {} }) : base(req)), onSession: (s) => r.sessions.push(s) }) });
    const p = r.connect(HOST, d);
    await vi.advanceTimersByTimeAsync(10);
    await p;
    const stop = d.subscribe(() => {});
    await vi.advanceTimersByTimeAsync(10);
    expect(streams).toBe(1);
    down = true;
    r.sessions.at(-1)!.close();
    await vi.advanceTimersByTimeAsync(20 * 60_000);
    down = false;
    await d.wake();
    await vi.advanceTimersByTimeAsync(20);
    expect(streams).toBe(2);
    expect(r.states.at(-1)?.phase).toBe('connected');
    stop();
    await d.disconnect();
  });

  it('backs off, parks while the page is hidden or offline, and goes on by itself afterwards', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] });
    let visible = true;
    let online = true;
    let dials = 0;
    let down = false;
    const r = rig(base, {}, { sleep: wakeable, visible: () => visible, online: () => online, relay: async () => (dials++, down ? Promise.reject(new Error('offline')) : transport()), ssh: fakeSsh({ handler: base, onSession: (s) => sessions.push(s) }) });
    const sessions: SshSession[] = [];
    const p = r.connect();
    await vi.advanceTimersByTimeAsync(10);
    await p;
    down = true;
    dials = 0;
    sessions.at(-1)!.close();
    await vi.advanceTimersByTimeAsync(10 * 60_000);
    expect(dials).toBeGreaterThan(5);
    expect(dials).toBeLessThan(50);
    for (const park of [() => (visible = false), () => ((visible = true), (online = false))]) {
      park();
      await vi.advanceTimersByTimeAsync(31_000);
      dials = 0;
      await vi.advanceTimersByTimeAsync(60 * 60_000);
      expect(dials).toBe(0);
      expect(vi.getTimerCount()).toBe(0);
    }
    online = true;
    down = false;
    await r.d.wake();
    await vi.advanceTimersByTimeAsync(20);
    expect(r.states.at(-1)?.phase).toBe('connected');
    expect(dials).toBe(1);
    await r.d.disconnect();
  });

  it('closes the SSH session of a server that was switched away from, and says it was cancelled', async () => {
    const closed: string[] = [];
    let open!: () => void;
    const gate = new Promise<void>((res) => (open = res));
    const r = rig(base);
    const inner = r.deps.ssh;
    let n = 0;
    const d = new WebDaemon({
      ...r.deps,
      ssh: async (t, o) => {
        const id = `s${++n}`;
        const s = await inner(t, o);
        if (id === 's1') await gate;
        const close = s.close;
        s.close = () => (closed.push(id), close());
        return s;
      },
    });
    const phasesOf = (a: ConnState[]) => a.map((s) => s.phase);
    const one = r.connect(HOST, d).then(() => 'won', (e: Error) => e.message);
    await vi.waitFor(() => expect(n).toBe(1));
    const states: ConnState[] = [];
    await d.connect(T, (s) => states.push(s));
    const before = r.states.length;
    open();
    expect(await one).toBe('Cancelled');
    await settle();
    expect(closed).toContain('s1');
    expect(closed).not.toContain('s2');
    expect(r.states.length).toBe(before);
    expect(phasesOf(states).at(-1)).toBe('connected');
    expect(await d.request('GET', '/v1/version')).toMatchObject({ version: '0.40.5' });
    await d.disconnect();
  });

  it('keeps only the last of two servers chosen at once', async () => {
    const r = rig(base);
    await r.connect();
    const states: ConnState[] = [];
    const late = r.d.connect(T, () => {}).then(() => 'won', (e: Error) => e.message);
    await r.d.connect(T, (s) => states.push(s));
    expect(await late).toBe('Cancelled');
    expect(states.map((s) => s.phase)).toEqual(['connecting', 'checking', 'starting', 'connected']);
    expect(r.sessions.length).toBe(2);
    await r.d.disconnect();
  });

  it('closes an SSH session that only opens after the setup deadline', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] });
    const close = vi.fn();
    let open!: (s: SshSession) => void;
    const r = rig(base, {}, { ssh: () => new Promise((res) => (open = res)) });
    await r.d.saveHost(HOST);
    await r.d.deviceKey();
    const p = r.d.connect(T, () => {}).catch((e: Error) => e);
    await vi.advanceTimersByTimeAsync(SETUP_MS + 1);
    expect(await p).toBeInstanceOf(Error);
    const exec = vi.fn();
    open({ onClose: null, close, exec });
    await vi.advanceTimersByTimeAsync(1);
    expect(close).toHaveBeenCalled();
    expect(exec).not.toHaveBeenCalled();
  });
});

describe('a reconnect under stress', () => {
  const timers = () => vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout', 'Date'] });

  const steps = async (p: Promise<unknown>) => {
    let done = false;
    void p.finally(() => (done = true)).catch(() => {});
    for (let i = 0; i < 10 || !done; i++) await vi.advanceTimersByTimeAsync(5);
    await p;
  };

  it('backs off when every new link dies as soon as it is up', async () => {
    timers();
    let dials = 0;
    let flap = false;
    const r = rig(base, {}, { sleep: wakeable, relay: async () => (dials++, transport()), ssh: fakeSsh({ handler: base, onSession: (s) => (r.sessions.push(s), flap && void setTimeout(() => s.close(), 100)) }) });
    await steps(r.connect());
    flap = true;
    r.sessions.at(-1)!.close();
    for (let i = 0; i < 600; i++) await vi.advanceTimersByTimeAsync(100);
    expect(dials).toBeGreaterThan(4);
    expect(dials).toBeLessThan(15);
    flap = false;
    await r.d.disconnect();
  });

  it('gives a dial that hangs a few seconds after a wake, not its whole deadline', async () => {
    timers();
    let hang = false;
    let dials = 0;
    const r = rig(base, {}, { sleep: wakeable, relay: () => (dials++, hang ? new Promise(() => {}) : Promise.resolve(transport())) });
    const p = r.connect();
    await vi.advanceTimersByTimeAsync(10);
    await p;
    await vi.advanceTimersByTimeAsync(STEADY_MS);
    hang = true;
    r.sessions.at(-1)!.close();
    await vi.advanceTimersByTimeAsync(1000);
    expect(dials).toBe(2);
    hang = false;
    await r.d.wake();
    await r.d.wake();
    await vi.advanceTimersByTimeAsync(PROBE_MS + 50);
    expect(dials).toBe(3);
    expect(r.states.at(-1)?.phase).toBe('connected');
    await r.d.disconnect();
  });

  it('replaces a dial that starts after the wake and hangs just as fast, and gives up its socket', async () => {
    timers();
    let hang = false;
    const dials: number[] = [];
    let open = 0;
    const relay = (_url: string, signal?: AbortSignal) => {
      dials.push(Date.now());
      if (!hang) return Promise.resolve(transport());
      open++;
      return new Promise<never>((_, reject) => signal!.addEventListener('abort', () => (open--, reject(new Error('aborted')))));
    };
    const r = rig(base, {}, { sleep: wakeable, relay });
    await steps(r.connect());
    await vi.advanceTimersByTimeAsync(STEADY_MS);
    r.proxies.at(-1)!.answerPings = false;
    hang = true;
    void r.d.wake();
    await vi.advanceTimersByTimeAsync(PROBE_MS + 10);
    await steps(Promise.resolve());
    expect(dials).toHaveLength(2);
    await vi.advanceTimersByTimeAsync(PROBE_MS + 1500);
    await steps(Promise.resolve());
    expect(dials).toHaveLength(3);
    expect(open).toBe(1);
    await vi.advanceTimersByTimeAsync(SETUP_MS - 5000);
    expect(dials).toHaveLength(3);
    await r.d.disconnect();
    expect(open).toBe(0);
  });

  it('leaves no short limit behind for a later dial when the wakes met one that worked', async () => {
    timers();
    let slow = 0;
    let dials = 0;
    const relay = (_u: string, signal?: AbortSignal) =>
      new Promise<RawTransport>((res, rej) => {
        dials++;
        signal?.addEventListener('abort', () => rej(new Error('aborted')));
        setTimeout(() => res(transport()), slow);
      });
    slow = 1000;
    const r = rig(base, {}, { sleep: wakeable, relay });
    const p = r.connect();
    await steps(r.d.deviceKey());
    void r.d.wake();
    void r.d.wake();
    await steps(p);
    for (let round = 0; round < 2; round++) {
      await vi.advanceTimersByTimeAsync(STEADY_MS);
      slow = 8000;
      dials = 0;
      r.sessions.at(-1)!.close();
      for (let i = 0; i < 100; i++) await vi.advanceTimersByTimeAsync(100);
      expect(dials).toBe(1);
      expect(r.states.at(-1)?.phase).toBe('connected');
      if (round) break;
      await vi.advanceTimersByTimeAsync(STEADY_MS);
      slow = 1000;
      r.sessions.at(-1)!.close();
      await vi.advanceTimersByTimeAsync(100);
      void r.d.wake();
      void r.d.wake();
      for (let i = 0; i < 20; i++) await vi.advanceTimersByTimeAsync(100);
    }
    await r.d.disconnect();
  });

  it.each([0, 1500])('backs off when an event stream that took %d ms to open ends at once every time', async (delay) => {
    timers();
    let streams = 0;
    const r = rig((req) => (req.path === '/v1/events' ? (streams++, { keep: (p, end) => (p('retry: 1\n\n'), end()) }) : base(req)), {}, { sleep: wakeable });
    await steps(r.connect());
    const send = r.proxies[0].send.bind(r.proxies[0]);
    r.proxies[0].send = (...a) => void setTimeout(() => send(...a), delay);
    const stop = r.d.subscribe(() => {});
    for (let i = 0; i < 600; i++) await vi.advanceTimersByTimeAsync(100);
    expect(streams).toBeGreaterThan(1);
    expect(streams).toBeLessThan(9);
    stop();
    await r.d.disconnect();
  });

  it('checks a new link on wake even while the old one is still being checked', async () => {
    timers();
    const r = rig(base, {}, { sleep: wakeable });
    await steps(r.connect());
    await vi.advanceTimersByTimeAsync(STEADY_MS);
    r.proxies.at(-1)!.answerPings = false;
    void r.d.wake();
    r.sessions.at(-1)!.close();
    await steps(Promise.resolve());
    expect(r.sessions.length).toBe(2);
    r.proxies.at(-1)!.answerPings = false;
    void r.d.wake();
    await vi.advanceTimersByTimeAsync(PROBE_MS);
    await vi.advanceTimersByTimeAsync(2000);
    await steps(Promise.resolve());
    expect(r.sessions.length).toBe(3);
    await r.d.disconnect();
  });

  it('does not reopen a stream that ends normally while the page is hidden or offline', async () => {
    timers();
    let visible = true;
    let online = true;
    let streams = 0;
    const events = { keep: (p: (s: string) => void, end: () => void) => (p('retry: 1\n\n'), void setTimeout(end, 1200)) };
    const r = rig((req) => (req.path === '/v1/events' ? (streams++, events) : base(req)), {}, { sleep: wakeable, visible: () => visible, online: () => online });
    await steps(r.connect());
    const stop = r.d.subscribe(() => {});
    await vi.advanceTimersByTimeAsync(3000);
    expect(streams).toBeGreaterThan(1);
    for (const park of [() => (visible = false), () => ((visible = true), (online = false))]) {
      park();
      await vi.advanceTimersByTimeAsync(5000);
      const before = streams;
      await vi.advanceTimersByTimeAsync(10 * 60_000);
      expect(streams).toBe(before);
    }
    online = true;
    const before = streams;
    void r.d.wake();
    await vi.advanceTimersByTimeAsync(10);
    expect(streams).toBe(before + 1);
    stop();
    await r.d.disconnect();
  });

  it('leaves a refused event stream alone while the page is hidden, and opens it on the way back', async () => {
    timers();
    let visible = true;
    let streams = 0;
    const r = rig((req) => (req.path === '/v1/events' ? (streams++, json({}, 503)) : base(req)), {}, { sleep: wakeable, visible: () => visible });
    const p = r.connect();
    await vi.advanceTimersByTimeAsync(10);
    await p;
    const stop = r.d.subscribe(() => {});
    await vi.advanceTimersByTimeAsync(1000);
    visible = false;
    await vi.advanceTimersByTimeAsync(31_000);
    const before = streams;
    await vi.advanceTimersByTimeAsync(10 * 60_000);
    expect(streams).toBe(before);
    visible = true;
    void r.d.wake();
    await vi.advanceTimersByTimeAsync(10);
    expect(streams).toBe(before + 1);
    stop();
    await r.d.disconnect();
  });

  it('keeps nothing of a server disconnected or deleted at any moment of the dial', async () => {
    for (const end of ['disconnect', 'deleteHost'] as const)
      for (let at = 0; at < 120; at++) {
        const open = new Set<SshSession>();
        const r = rig(base, {}, { ssh: async (t, o) => {
          const s = await fakeSsh({ handler: base })(t, o);
          const close = s.close.bind(s);
          s.close = () => (open.delete(s), close());
          open.add(s);
          return s;
        } });
        await r.d.saveHost(HOST);
        const p = r.d.connect(T, (s) => (r.states.push(s), s.prompt && void r.d.answerPrompt(s.prompt.id, 'yes'))).catch(() => {});
        for (let i = 0; i < at; i++) await Promise.resolve();
        const states = r.states.length;
        await (end === 'disconnect' ? r.d.disconnect() : r.d.deleteHost('h1'));
        await p;
        await flush();
        expect([end, at, open.size]).toEqual([end, at, 0]);
        if (states) expect(r.states.at(-1)?.phase).not.toBe('error');
      }
  });

  it('forgets a terminal that ended before it was attached', async () => {
    const r = rig((req) => (req.path === '/v1/terms/gone/io' ? { upgrade: (w) => (w.send(utf8('bye')), w.close()) } : base(req)));
    await r.connect();
    const downs = (r.d as unknown as { downs: Set<unknown> }).downs;
    for (let i = 0; i < 5; i++) await r.d.attachTerm('gone', () => {});
    expect(downs.size).toBe(0);
    await r.d.disconnect();
  });
});

describe('hosts and keys', () => {
  it('saves, edits and deletes servers, always as key auth', async () => {
    const r = rig(base);
    expect(await r.d.savedHosts()).toEqual([]);
    const [a] = await r.d.saveHost({ ...HOST, id: '', auth: 'password', rememberPassword: true, jump: { host: 'j', port: 22, user: 'u' } });
    expect(a.id).toHaveLength(8);
    expect(a).toMatchObject({ auth: 'key', rememberPassword: false, jump: null });
    expect((await r.d.saveHost({ ...a, label: 'Renamed' }))[0].label).toBe('Renamed');
    await r.d.saveHost({ ...HOST, id: 'second' });
    expect(await r.d.deleteHost(a.id)).toHaveLength(1);
  });

  it('creates, replaces and rejects bad keys, and refuses what the browser cannot do', async () => {
    const r = rig(base);
    const a = await r.d.deviceKey();
    expect((await r.d.deviceKey()).fingerprint).toBe(a.fingerprint);
    expect((await r.d.newDeviceKey('ed25519')).fingerprint).not.toBe(a.fingerprint);
    await expect(r.d.importDeviceKey('garbage')).rejects.toThrow();
    expect((await r.d.forgetPreviousDeviceKey()).keys).toHaveLength(1);
    await expect(r.d.sendDeviceKey('x')).rejects.toMatchObject({ status: 501 });
    await expect(r.d.removeOldDeviceKey('x')).rejects.toMatchObject({ status: 501 });
  });

  it('reports itself as a mobile-style web client without local network, SSH config or forwards', async () => {
    const r = rig(base);
    expect(await r.d.platform()).toEqual({ os: 'web', mobile: true });
    expect(await r.d.sshHosts()).toEqual([]);
    expect((await r.d.localNetworkStatus()).status).toBe('notApplicable');
    await r.d.openLocalNetworkSettings();
    await r.d.dropSlots();
    await r.d.configurePorts({ autoForward: true, ignore: [], localhostOnly: true });
    await r.d.unforwardPort(1);
    await expect(r.d.forwardPort(80)).rejects.toMatchObject({ status: 501 });
    await expect(r.d.restartServer()).rejects.toMatchObject({ status: 501 });
    const ports = vi.fn();
    r.d.watchPorts(ports)();
    expect(ports).toHaveBeenCalledWith({ remote: true, detected: [], forwards: [] });
  });
});

describe('uploads and clipboard', () => {
  it('uploads a pasted file once through the daemon and reports progress', async () => {
    let seen = '';
    const r = rig((req) => (req.path.startsWith('/v1/uploads') ? ((seen = `${req.path} ${req.headers.get('content-type')} ${text(req.body)}`), json({ path: '/p/a.png', name: 'a.png', size: 3 }, 201)) : base(req)));
    await r.connect();
    const path = await r.d.savePaste('a b.png', utf8('png'));
    const progress: number[] = [];
    expect((await r.d.uploadFile(path, (p) => progress.push(p.sent))).name).toBe('a.png');
    expect(seen).toBe('/v1/uploads?name=a%20b.png application/octet-stream png');
    expect(progress).toEqual([0, 3]);
    await expect(r.d.uploadFile(path)).rejects.toMatchObject({ status: 400 });
    await r.d.disconnect();
  });

  it('reports an upload the daemon refuses and a path on this device', async () => {
    const r = rig((req) => (req.path.startsWith('/v1/uploads') ? json({ error: 'too large' }, 413) : base(req)));
    await r.connect();
    await expect(r.d.uploadFile(await r.d.savePaste('x', utf8('y')))).rejects.toMatchObject({ status: 413, message: 'too large' });
    await expect(r.d.uploadFile('/home/me/file')).rejects.toThrow('Pick the file in the browser');
    await r.d.disconnect();
  });

  it('says why it cannot copy or paste where the browser offers no clipboard', async () => {
    vi.stubGlobal('navigator', {});
    const r = rig(base);
    await expect(r.d.copyText('hi')).rejects.toThrow('blocks the clipboard');
    await expect(r.d.pasteText()).rejects.toThrow('blocks the clipboard');
  });

  it('copies and pastes through the browser clipboard and saves downloads through a link', async () => {
    const writeText = vi.fn();
    vi.stubGlobal('navigator', { clipboard: { writeText, readText: async () => 'pasted' } });
    const click = vi.fn();
    vi.stubGlobal('document', { createElement: () => ({ click }) });
    vi.stubGlobal('URL', { createObjectURL: () => 'blob:x', revokeObjectURL: () => {} });
    const r = rig(base);
    await r.d.copyText('hi');
    expect(writeText).toHaveBeenCalledWith('hi');
    expect(await r.d.pasteText()).toBe('pasted');
    expect(await r.d.saveDownload('out.txt', utf8('x'))).toBe('out.txt');
    expect(click).toHaveBeenCalled();
  });
});
