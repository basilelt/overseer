import { DaemonError } from '../daemon/client';
import type { AcpRow } from '../types';
import type { AcpAgent, AcpAuthMethod, AcpEvent, AcpEventsPage, AcpModes, AcpPlanEntry, AcpSession, AcpState, AcpToolCall, PermissionOption } from './types';

const PAGE = 500;
const MAX_WAIT_MS = 60_000;
const MAX_LIVE = 16;
const KEEP = 4000;

type Proc = 'starting' | 'ready' | 'stopped' | 'failed' | 'auth_required';

interface Ask {
  options: string[];
  done: (outcome: { outcome: 'selected'; optionId: string } | { outcome: 'cancelled' }) => void;
}

interface Live {
  id: string;
  agent: AcpAgent;
  cwd: string;
  parent: string | null;
  proc: Proc;
  busy: boolean;
  error: string | null;
  stderr: string[];
  events: AcpEvent[];
  next: number;
  asks: Map<string, Ask>;
  askedAt: number;
  title: string | null;
  modes: AcpModes;
  plan: AcpPlanEntry[];
  turn: number;
  reply: string;
  authMethods: AcpAuthMethod[];
  createdAt: number;
  updatedAt: number;
  waiters: Set<() => void>;
  timers: Set<ReturnType<typeof setTimeout>>;
  cancelled: boolean;
  pending: string[];
  turnError: string | null;
  stopReason: string | null;
  announced: string;
  authDone?: boolean;
  gen: number;
}

const fixture = (id: string, name: string, over: Partial<AcpAgent> = {}): AcpAgent => ({
  id,
  name,
  agent: null,
  installed: true,
  available: true,
  via: 'binary',
  install: `install ${name}`,
  ...over,
});

export const MOCK_ACP_AGENTS: AcpAgent[] = [
  fixture('claude', 'Claude Agent', { agent: 'claude', via: 'npx', installed: false, install: 'npm install -g @agentclientprotocol/claude-agent-acp' }),
  fixture('codex', 'Codex CLI', { agent: 'codex' }),
  fixture('gemini', 'Gemini CLI', { agent: 'gemini' }),
  fixture('goose', 'Goose', { install: 'brew install block-goose-cli' }),
  fixture('opencode', 'OpenCode', { agent: 'opencode' }),
  fixture('qwen', 'Qwen Code', { installed: false, via: 'npx', install: 'npm install -g @qwen-code/qwen-code' }),
  fixture('kimi', 'Kimi Code', { installed: false, available: false, via: null, install: 'uv tool install kimi-cli' }),
  fixture('kiro', 'Kiro CLI'),
  fixture('cline', 'Cline', { installed: false, available: false, via: null, install: 'npm install -g cline' }),
  fixture('auggie', 'Auggie', { installed: false, available: false, via: null, install: 'npm install -g @augmentcode/auggie' }),
  fixture('junie', 'Junie'),
  fixture('droid', 'Droid', { installed: false, available: false, via: null, install: 'curl -fsSL https://app.factory.ai/cli | sh' }),
];

const MODES: AcpModes = { currentModeId: 'default', availableModes: [{ id: 'default', name: 'Default' }, { id: 'plan', name: 'Plan' }] };
const FULL_CALL: AcpToolCall = {
  toolCallId: 'c2',
  title: 'Tidy up',
  kind: 'execute',
  rawInput: { command: `rm -rf ${Array.from({ length: 60 }, (_, i) => `build/output/package-${i}`).join(' ')}`, cwd: '/srv/project', timeout: 60 },
  content: [
    { type: 'diff', path: '/srv/project/src/one.ts', oldText: 'const a = 1;\n', newText: 'const a = 2;\n' },
    { type: 'diff', path: '/srv/project/src/two.ts', oldText: null, newText: Array.from({ length: 40 }, (_, i) => `added line ${i}\n`).join('') },
  ],
  locations: [{ path: '/srv/project/src/three.ts' }],
};
const ALLOW: PermissionOption[] = [
  { optionId: 'allow', name: 'Allow', kind: 'allow_once' },
  { optionId: 'deny', name: 'Deny', kind: 'reject_once' },
];

const err = (code: number, msg: string) => new DaemonError(code, msg, { error: msg });

export class MockAcp {
  private live = new Map<string, Live>();
  private n = 0;
  private askN = 0;

  constructor(
    private bootMs = 150,
    private stepMs = 40,
    private publish: (type: 'acp.updated' | 'acp.removed', data: unknown) => void = () => {},
  ) {}

  private now() {
    return Date.now();
  }

  private later(s: Live, ms: number, f: () => void) {
    const t = setTimeout(() => {
      s.timers.delete(t);
      f();
    }, ms);
    s.timers.add(t);
  }

  private push(s: Live, ev: Omit<AcpEvent, 'seq' | 'at'>) {
    const e = { ...ev, seq: s.next++, at: this.now() } as AcpEvent;
    s.events.push(e);
    if (s.events.length > KEEP) s.events.shift();
    s.updatedAt = e.at ?? s.updatedAt;
    this.announce(s);
    for (const w of [...s.waiters]) w();
    return e;
  }

  private row(s: Live): AcpRow {
    return { id: s.id, agent: s.agent.id, name: s.agent.name, cwd: s.cwd, parent: s.parent, state: this.stateOf(s), needsInput: s.asks.size > 0, ask: s.asks.size || s.proc === 'auth_required' ? s.askedAt : null, error: s.error, turnError: s.turnError, stopReason: s.stopReason, title: s.title, createdAt: s.createdAt, updatedAt: s.updatedAt };
  }

  private announce(s: Live) {
    const row = this.row(s);
    const sig = JSON.stringify({ ...row, updatedAt: null });
    if (sig === s.announced) return;
    s.announced = sig;
    this.publish('acp.updated', { session: row });
  }

  private setProc(s: Live, p: Proc, error: string | null = null) {
    s.proc = p;
    s.error = error;
    this.push(s, error ? { t: 'state', state: p, error } : { t: 'state', state: p });
  }

  private stateOf(s: Live): AcpState {
    return s.busy && s.proc === 'ready' ? 'busy' : s.proc;
  }

  private json(s: Live): AcpSession {
    return {
      id: s.id,
      agent: s.agent.id,
      name: s.agent.name,
      cwd: s.cwd,
      parent: s.parent,
      state: this.stateOf(s),
      needsInput: s.asks.size > 0,
      error: s.error,
      turnError: s.turnError,
      stopReason: s.stopReason,
      unsent: s.pending.length ? s.pending.join('\n') : null,
      title: s.title,
      agentInfo: { name: 'stub', version: '0' },
      authMethods: s.authMethods,
      modes: structuredClone(s.modes),
      models: null,
      commands: [],
      plan: structuredClone(s.plan),
      turn: s.turn,
      lastReply: s.reply,
      next: s.next,
      stderr: s.stderr.slice(-20),
      createdAt: s.createdAt,
      updatedAt: s.updatedAt,
    };
  }

  private boot(s: Live) {
    const gen = ++s.gen;
    this.setProc(s, 'starting');
    this.later(s, this.bootMs, () => {
      if (s.gen !== gen) return;
      if (s.agent.id === 'junie') {
        s.stderr = ['stub refuses to start'];
        this.end(s, s.turn, 'error', 'the agent exited during startup');
        return this.setProc(s, 'failed', 'the agent exited during startup');
      }
      if (s.agent.id === 'kiro' && !s.authMethods.length) {
        s.authMethods = [{ id: 'login', name: 'Sign in with Kiro' }];
      }
      if (s.agent.id === 'kiro' && !s.authDone) {
        s.askedAt = Math.max(Date.now(), s.askedAt + 1);
        this.setProc(s, 'auth_required', 'Authentication required');
        return this.end(s, s.turn, 'error', 'the session is auth_required');
      }
      this.setProc(s, 'ready');
      this.flush(s);
    });
  }

  private get(id: string): Live {
    if (!/^[A-Za-z0-9_-]+$/.test(id)) throw err(400, 'invalid session id');
    const s = this.live.get(id);
    if (!s) throw err(404, `no ACP session ${id}`);
    return s;
  }

  private say(s: Live, text: string, kind = 'agent_message_chunk') {
    if (kind === 'agent_message_chunk') s.reply += text;
    this.push(s, { t: 'update', update: { sessionUpdate: kind, content: { type: 'text', text } } });
  }

  private end(s: Live, turn: number, stop: string, error?: string) {
    if (!s.busy) return;
    s.busy = false;
    s.stopReason = stop;
    const unsent = s.pending.length ? { unsent: true } : {};
    if (!s.pending.length) s.turnError = error ?? null;
    this.push(s, { t: 'turn_end', turn, stopReason: stop, text: s.reply, ...unsent, ...(error ? { error } : {}) });
  }

  private step(s: Live, turn: number, gen: number, steps: (() => void)[]) {
    const run = (i: number) => {
      if (s.gen !== gen || !s.busy || s.turn !== turn) return;
      if (s.cancelled) return this.end(s, turn, 'cancelled');
      if (i >= steps.length) return this.end(s, turn, 'end_turn');
      steps[i]();
      this.later(s, this.stepMs, () => run(i + 1));
    };
    this.later(s, this.stepMs, () => run(0));
  }

  private script(s: Live, turn: number, text: string) {
    const gen = s.gen;
    const [cmd] = text.split(' ');
    const say = (t: string) => () => this.say(s, t);
    const update = (u: Record<string, unknown>) => () => void this.push(s, { t: 'update', update: u as { sessionUpdate: string } });
    switch (cmd) {
      case 'tool':
        return this.step(s, turn, gen, [
          update({ sessionUpdate: 'tool_call', toolCallId: 'c1', title: 'Run ls', kind: 'execute', status: 'pending', rawInput: { command: 'ls -la' } }),
          update({ sessionUpdate: 'tool_call_update', toolCallId: 'c1', status: 'completed', content: [{ type: 'content', content: { type: 'text', text: 'total 0\nREADME.md\nsrc' } }] }),
          say('tool ran'),
        ]);
      case 'task':
        return this.step(s, turn, gen, [
          update({ sessionUpdate: 'plan', entries: [{ content: 'explore', priority: 'high', status: 'completed' }, { content: 'write', priority: 'low', status: 'in_progress' }] }),
          update({ sessionUpdate: 'tool_call', toolCallId: 't1', title: 'Task', kind: 'other', status: 'in_progress', rawInput: { subagent_type: 'Explore', description: 'Map it', model: 'haiku' } }),
          ...(text.includes('hold') ? [] : [update({ sessionUpdate: 'tool_call_update', toolCallId: 't1', status: 'completed' }), say('delegated')]),
        ]);
      case 'plan':
        return this.step(s, turn, gen, [
          update({ sessionUpdate: 'plan', entries: [{ content: 'step one', priority: 'high', status: 'completed' }, { content: 'step two', priority: 'medium', status: 'in_progress' }, { content: 'step three', priority: 'low', status: 'pending' }] }),
          update({ sessionUpdate: 'agent_thought_chunk', content: { type: 'text', text: 'thinking about the plan' } }),
          () => {
            s.modes.currentModeId = 'plan';
            this.push(s, { t: 'update', update: { sessionUpdate: 'current_mode_update', currentModeId: 'plan' } });
          },
          () => {
            s.title = 'Stub title';
            this.push(s, { t: 'update', update: { sessionUpdate: 'session_info_update', title: 'Stub title' } });
          },
          say('planned'),
        ]);
      case 'edit':
        return this.step(s, turn, gen, [
          update({ sessionUpdate: 'tool_call', toolCallId: 'c3', title: 'Edit src/app.ts', kind: 'edit', status: 'in_progress', locations: [{ path: `${s.cwd}/src/app.ts` }] }),
          update({ sessionUpdate: 'tool_call_update', toolCallId: 'c3', status: 'completed', content: [{ type: 'diff', path: `${s.cwd}/src/app.ts`, oldText: 'const a = 1;\n', newText: 'const a = 2;\nconst b = 3;\n' }] }),
          say('# Done\n\nChanged `a` and added `b`.'),
        ]);
      case 'perm':
        return this.later(s, this.stepMs, () => {
          if (s.gen !== gen || !s.busy) return;
          const req = `p${++this.askN}`;
          s.askedAt = Math.max(Date.now(), s.askedAt + 1);
          s.asks.set(req, {
            options: ALLOW.map((o) => o.optionId),
            done: (o) =>
              this.later(s, this.stepMs, () => {
                if (s.gen !== gen) return;
                this.say(s, o.outcome === 'selected' ? `perm:${o.optionId}` : 'perm:cancelled');
                this.end(s, turn, s.cancelled ? 'cancelled' : 'end_turn');
              }),
          });
          this.push(s, { t: 'permission', reqId: req, toolCall: text.includes('full') ? FULL_CALL : { toolCallId: 'c2', title: 'Edit file' }, options: ALLOW });
        });
      case 'slow': {
        this.say(s, 'working');
        const tick = (i: number) => {
          if (s.gen !== gen || !s.busy || s.turn !== turn) return;
          if (s.cancelled) return this.end(s, turn, 'cancelled');
          if (i >= 600) return this.end(s, turn, 'end_turn');
          this.later(s, 100, () => tick(i + 1));
        };
        return this.later(s, 100, () => tick(0));
      }
      case 'crash':
        return this.later(s, this.stepMs, () => {
          s.gen++;
          this.end(s, turn, 'error', 'the agent exited (code 1): stub crashed');
          this.setProc(s, 'stopped', 'the agent exited (code 1): stub crashed');
        });
      case 'error':
        return this.later(s, this.stepMs, () => this.end(s, turn, 'error', 'the agent reported an internal error'));
      case 'bigout':
        return this.step(s, turn, gen, [
          update({ sessionUpdate: 'tool_call', toolCallId: 'c4', title: 'Run seq 1 400', kind: 'execute', status: 'completed', rawInput: { command: 'seq 1 400' }, content: [{ type: 'content', content: { type: 'text', text: Array.from({ length: 400 }, (_, i) => String(i + 1)).join('\n') } }] }),
        ]);
      default:
        return this.step(s, turn, gen, [say('echo: '), say(text)]);
    }
  }

  private requireSlot() {
    if ([...this.live.values()].filter((x) => x.proc !== 'stopped' && x.proc !== 'failed').length >= MAX_LIVE) throw err(429, `at most ${MAX_LIVE} ACP agents can run at once; stop one first`);
  }

  private start(body: any): AcpSession {
    const agent = MOCK_ACP_AGENTS.find((a) => a.id === (body?.agent ?? ''));
    if (!agent) throw err(400, `unknown ACP agent ${body?.agent ?? ''}`);
    const cwd = String(body?.cwd ?? '');
    if (!cwd.startsWith('/')) throw err(400, 'cwd must be an absolute path');
    if (!agent.available) throw err(424, `${agent.name} is not installed: ${agent.install}`);
    this.requireSlot();
    const id = `01MOCK${String(++this.n).padStart(6, '0')}`;
    const s: Live = {
      id,
      agent,
      cwd,
      parent: null,
      proc: 'starting',
      busy: false,
      error: null,
      stderr: [],
      events: [],
      next: 1,
      asks: new Map(),
      askedAt: 0,
      title: null,
      modes: structuredClone(MODES),
      plan: [],
      turn: 0,
      reply: '',
      authMethods: [],
      createdAt: this.now(),
      updatedAt: this.now(),
      waiters: new Set(),
      timers: new Set(),
      cancelled: false,
      pending: [],
      turnError: null,
      stopReason: null,
      announced: '',
      gen: 0,
    };
    this.live.set(id, s);
    this.boot(s);
    const first = typeof body?.text === 'string' ? body.text.trim() : '';
    if (first) this.accept(s, first);
    return this.json(s);
  }

  private prompt(s: Live, text: string): { turn: number } {
    if (s.busy) throw err(409, 'the agent is already working on a prompt');
    if (s.proc === 'starting') throw err(409, 'the agent is still starting');
    if (s.proc === 'auth_required') throw err(409, 'the agent needs authentication');
    const stopped = s.proc !== 'ready';
    if (stopped) this.requireSlot();
    this.accept(s, text);
    if (stopped) this.boot(s);
    else this.deliver(s);
    return { turn: s.turn };
  }

  private accept(s: Live, text: string) {
    s.busy = true;
    s.cancelled = false;
    s.turn++;
    s.reply = '';
    s.turnError = null;
    s.stopReason = null;
    s.pending.push(text);
    this.push(s, { t: 'prompt', turn: s.turn, content: [{ type: 'text', text }] });
  }

  private deliver(s: Live) {
    const text = s.pending.join('\n');
    s.pending = [];
    if (!text) return this.end(s, s.turn, 'cancelled');
    this.script(s, s.turn, text);
  }

  private flush(s: Live) {
    if (s.busy) return this.deliver(s);
    if (!s.pending.length) return;
    s.busy = true;
    s.cancelled = false;
    s.reply = '';
    s.turnError = null;
    s.stopReason = null;
    this.push(s, { t: 'sent', turn: s.turn });
    this.deliver(s);
  }

  private cancelAsks(s: Live) {
    for (const [req, a] of [...s.asks]) {
      s.asks.delete(req);
      const outcome = { outcome: 'cancelled' as const };
      a.done(outcome);
      this.push(s, { t: 'permission_resolved', reqId: req, outcome });
    }
  }

  private stop(s: Live) {
    s.gen++;
    this.cancelAsks(s);
    for (const t of s.timers) clearTimeout(t);
    s.timers.clear();
    this.end(s, s.turn, 'cancelled');
    if (s.proc !== 'stopped') this.setProc(s, 'stopped');
  }

  private events(s: Live, after: number, wait: number): AcpEventsPage | Promise<AcpEventsPage> {
    const page = (): AcpEventsPage => {
      const first = s.events[0]?.seq ?? s.next;
      const out = s.events.filter((e) => e.seq > after).slice(0, PAGE);
      return {
        events: out,
        next: out.length ? out[out.length - 1].seq : Math.max(after, s.next - 1),
        gap: after !== 0 && after + 1 < first,
        state: this.stateOf(s),
        needsInput: s.asks.size > 0,
      };
    };
    if (s.next > after + 1 || wait <= 0) return page();
    return new Promise((resolve) => {
      let timer: ReturnType<typeof setTimeout>;
      const done = () => {
        clearTimeout(timer);
        s.waiters.delete(done);
        resolve(page());
      };
      s.waiters.add(done);
      timer = setTimeout(done, Math.min(wait, MAX_WAIT_MS));
    });
  }

  delegate(id: string, parent: string) {
    this.get(id).parent = parent;
  }

  list(): AcpSession[] {
    return [...this.live.values()].map((s) => this.json(s)).sort((a, b) => (b.updatedAt ?? 0) - (a.updatedAt ?? 0));
  }

  liveRows(): AcpRow[] {
    return [...this.live.values()].map((s) => this.row(s)).sort((a, b) => (b.updatedAt ?? 0) - (a.updatedAt ?? 0));
  }

  route(method: string, path: string, q: URLSearchParams, body: any): unknown {
    const m = path.match(/^\/v1\/acp\/(agents|sessions)(?:\/([^/]+)(?:\/([^/]+)(?:\/([^/]+))?)?)?$/);
    if (!m) return undefined;
    const [, top, rawId, action, sub] = m;
    if (top === 'agents') {
      if (method === 'GET' && !rawId) return structuredClone(MOCK_ACP_AGENTS);
      return undefined;
    }
    if (!rawId) {
      if (method === 'GET') return q.get('live') === '1' ? this.liveRows() : this.list();
      if (method === 'POST') return this.start(body);
      return undefined;
    }
    const id = decodeURIComponent(rawId);
    if (!action) {
      if (method === 'GET') return this.json(this.get(id));
      if (method === 'DELETE') {
        const s = this.get(id);
        this.stop(s);
        this.live.delete(id);
        this.publish('acp.removed', { id });
        return { ok: true };
      }
      return undefined;
    }
    if (method === 'GET' && action === 'events') {
      const s = this.get(id);
      const num = (k: string) => {
        const v = q.get(k);
        return v !== null && /^\d+$/.test(v) ? Number(v) : 0;
      };
      return this.events(s, num('after'), num('wait'));
    }
    if (method !== 'POST') return undefined;
    const s = this.get(id);
    switch (action) {
      case 'prompt': {
        let text: string | undefined;
        if (Array.isArray(body?.content)) {
          if (!body.content.length || !body.content.every((b: any) => typeof b?.type === 'string')) throw err(400, 'content must be a non-empty list of ACP content blocks');
          text = body.content.map((b: any) => b.text ?? '').join('\n');
        } else text = typeof body?.text === 'string' ? body.text.trim() : '';
        if (!text) throw err(400, 'text is required');
        return this.prompt(s, text);
      }
      case 'cancel': {
        const busy = s.busy;
        if (busy) s.cancelled = true;
        this.cancelAsks(s);
        if (!s.pending.length) return { ok: true, cancelling: busy };
        const unsent = s.pending.join('\n');
        const from = s.events.filter((e) => e.t === 'prompt').at(-s.pending.length)?.seq;
        s.pending = [];
        this.push(s, { t: 'taken_back', turn: s.turn, from });
        return { ok: true, cancelling: busy, unsent };
      }
      case 'stop':
        this.stop(s);
        return { ok: true };
      case 'resume':
        if (s.proc === 'ready' || s.proc === 'starting' || s.proc === 'auth_required') throw err(409, `the session is ${s.proc}`);
        this.requireSlot();
        this.boot(s);
        return this.json(s);
      case 'config': {
        if (s.proc !== 'ready') throw err(409, `the session is ${s.proc}`);
        if (typeof body?.modeId === 'string') {
          s.modes.currentModeId = body.modeId;
          this.push(s, { t: 'update', update: { sessionUpdate: 'current_mode_update', currentModeId: body.modeId } });
        } else if (typeof body?.modelId !== 'string' && !(typeof body?.configId === 'string' && body && 'value' in body)) throw err(400, 'send modeId, modelId or configId with value');
        return { ok: true };
      }
      case 'authenticate': {
        if (typeof body?.methodId !== 'string') throw err(400, 'methodId is required');
        if (s.proc !== 'auth_required') throw err(409, 'the session does not wait for authentication');
        if (!s.authMethods.some((a) => a.id === body.methodId)) throw err(400, `unknown auth method ${body.methodId}`);
        s.authDone = true;
        this.setProc(s, 'starting');
        this.setProc(s, 'ready');
        this.flush(s);
        return this.json(s);
      }
      case 'permissions': {
        const req = decodeURIComponent(sub ?? '');
        const a = s.asks.get(req);
        if (!a) throw err(404, `no pending permission ${req}`);
        let outcome: { outcome: 'selected'; optionId: string } | { outcome: 'cancelled' };
        if (body?.cancelled === true) outcome = { outcome: 'cancelled' };
        else {
          if (typeof body?.optionId !== 'string') throw err(400, 'optionId or cancelled is required');
          if (!a.options.includes(body.optionId)) throw err(400, `option ${body.optionId} is not offered`);
          outcome = { outcome: 'selected', optionId: body.optionId };
        }
        s.asks.delete(req);
        a.done(outcome);
        this.push(s, { t: 'permission_resolved', reqId: req, outcome });
        return { ok: true };
      }
    }
    return undefined;
  }
}
