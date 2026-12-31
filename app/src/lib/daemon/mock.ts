import { mockReviewRequests } from '../github/mock';
import { mockUsage } from '../usage/mock';
import { MockAcp } from '../acp/mock';
import { DaemonError, type DaemonClient, type TermIO } from './client';
import { phoneParam } from '../mobile/layout';
import { MockGit } from '../git/mockGit';
import { MockScm } from '../git/mockScm';
import { bigDiff, bigPatch, MockReview } from '../review/mock';
import { MockExtensions } from '../extensions/mock';
import { chatPage, folded, mockScreen, MOCK_COMMANDS, seedAgentChat, seedChat } from '../chat/mock';
import type { Proof, Effort, HookResult, HooksStatus, SwitchboardStatus, Profile, ProfileChip, ProfilesStore, SourceItem, SourceItems, SubagentDef, TaskSource, TaskType, Quorum, SessionCost, TaskCost } from '../types';
import { PROOF_DARK, PROOF_LIGHT } from '../proof/mock-images';
import { checkAttach, checkCapture, MAX_COUNT, mimeOf } from '../proof/validate';
import { mockSystem } from '../system/mock';
import { resolveProfile, TASK_TYPES } from '../profiles/profiles';
import { fileKind } from '../files';
import { cleanTitle } from '../tabs/titles';
import { cleanNote, NOTES_MAX, type NotesReply } from '../notes';
import { SESSION_STATUSES, TASK_STATUSES, isDone, isRunning, isUnstarted } from '../kanban/task-status';
import { attachProblem, IMAGE_EXTS, VIDEO_EXTS } from '../feedback/feedback';
import { isShellId } from '../agents';
import type { DirListing } from '../dirs';
import type { Action, Proposal, Result } from '../workspace/organize';
import type {
  DeviceKey, KeystoreState,
  DeviceKeyHost,
  KeyInfo,
  PlatformInfo,
  SavedHost,
  LocalNetworkReport,
  BroadcastRequest,
  BroadcastResponse,
  ChatEntry,
  BroadcastResult,
  Folder,
  Group,
  Workspace,
  Activity,
  Agent,
  AgentInfo,
  ConnPhase,
  ConnState,
  DaemonEvent,
  Diff,
  EventType,
  Forward,
  HostTarget,
  LocalLine,
  NewTask,
  Note,
  TaskMessage,
  NewTerm,
  Port,
  PortSettings,
  PortsState,
  Project,
  SshHost,
  Task,
  TaskStatus,
  Term,
  UploadProgress,
  UploadResult,
  Lifecycle,
  LifecyclePatch,
  UninstallReport,
} from '../types';

export const AUTO_APPROVE_ARGS: Record<string, string[]> = {
  claude: ['--permission-mode', 'auto'],
  codex: ['--ask-for-approval', 'never'],
  gemini: ['--approval-mode=yolo'],
  agy: ['--mode=auto'],
  opencode: ['--auto'],
  copilot: ['--allow-all'],
  cursor: ['--force'],
  vibe: ['--auto-approve'],
  maki: ['--yolo'],
};

const MIN = 60_000;

const HOME = '/home/alice';
const ROOT = HOME;
const REPOS: Record<string, { path: string; repo: string }> = {
  webshop: { path: `${HOME}/Documents/Github/work/webshop`, repo: 'github.com/acme/webshop' },
  'overseer': { path: `${HOME}/Documents/Github/work/overseer`, repo: 'github.com/basilelt/overseer' },
  'infra-lab': { path: `${HOME}/infra-lab`, repo: 'github.com/alice/infra-lab' },
  compilers: { path: `${HOME}/Documents/Github/uni/compilers`, repo: 'github.com/uni/compilers' },
  'os-labs': { path: `${HOME}/Documents/Github/uni/os-labs`, repo: 'github.com/uni/os-labs' },
};
const repoPath = (name: string) => REPOS[name].path;

export const DAEMON_ERRORS = {
  noTerm: { text: (id: string) => `no term ${id}` },
  termStillRunning: { text: 'term is still running; kill it first' },
  termExited: { text: 'term has exited' },
  killNeedsConfirm: { text: 'kill needs {"confirm":true}' },
  termSize: { text: 'cols and rows must be integers in 1..=1000' },
  termSizeRequired: { text: 'cols and rows required' },
  shellInQuorum: { text: 'shell cannot join a quorum' },
  sessionTaskStatus: { text: 'a session task follows its session: status must be one of in_progress, in_testing, merged, completed' },
  bodyTooLarge: { text: 'request body exceeds 1 MiB' },
} as const;

const ALL_EFFORTS = ['low', 'medium', 'high', 'max'] as const;
const AGY_EFFORTS: Effort[] = ['low', 'medium', 'high', 'xhigh', 'max'];

export const MOCK_AGENTS: AgentInfo[] = [
  { id: 'claude', name: 'Claude Code', installed: true, version: '2.1.4', models: ['opus', 'sonnet', 'haiku', 'fable'], efforts: [...ALL_EFFORTS], resume: true, verified: true, sessions: true, turns: true },
  { id: 'codex', name: 'Codex', installed: true, version: '0.58.0', efforts: [...ALL_EFFORTS], resume: true, verified: true, sessions: true, turns: true },
  { id: 'gemini', name: 'Gemini CLI', installed: true, version: '0.21.0', efforts: [], resume: true, verified: true, sessions: true, turns: false },
  { id: 'agy', name: 'Antigravity', installed: true, version: '1.4.2', efforts: AGY_EFFORTS, resume: false, verified: true, sessions: false, turns: false },
  { id: 'opencode', name: 'opencode', installed: false, efforts: [], resume: true, verified: true, install: 'npm install -g --allow-scripts=opencode-ai opencode-ai', installable: true, sessions: false, turns: false },
  { id: 'amp', name: 'Amp', installed: false, models: [], efforts: [...ALL_EFFORTS], resume: true, verified: true, install: 'npm install -g --allow-scripts=@ampcode/cli @sourcegraph/amp', installable: true, sessions: false, turns: false },
  { id: 'copilot', name: 'Copilot CLI', installed: true, version: '0.0.354', efforts: [...ALL_EFFORTS], resume: true, verified: true, sessions: false, turns: false },
  { id: 'cursor', name: 'Cursor Agent', installed: false, efforts: [], resume: true, verified: false, install: 'curl https://cursor.com/install -fsS | bash', installable: true, sessions: false, turns: false },
  { id: 'vibe', name: 'Mistral Vibe', installed: true, version: 'vibe 3.1.2', models: [], efforts: [], resume: true, verified: true, install: 'uv tool install mistral-vibe', sessions: true, turns: true },
  { id: 'pi', name: 'Pi', installed: true, version: '1.12.0', efforts: AGY_EFFORTS, resume: true, verified: true, install: 'npm install -g --ignore-scripts @earendil-works/pi-coding-agent', installable: true, sessions: true, turns: true },
  { id: 'maki', name: 'Maki', installed: true, version: '0.8.3', efforts: [], resume: true, verified: true, install: 'curl -fsSL https://maki.sh/install.sh | sh', installable: true, sessions: true, turns: true },
  { id: 'shell', name: 'Shell', installed: true, models: [], efforts: [], resume: false, verified: true, sessions: false, turns: false },
];

export const MOCK_PROFILES: ProfilesStore = {
  default: '',
  scopes: {},
  types: {},
  taskTypes: ['fix', 'feature', 'engineering', 'refactor', 'triage'],
  profiles: [
    {
      id: 'economy',
      name: 'Economy',
      builtin: true,
      agents: {
        claude: { model: 'sonnet', effort: 'low', subagentModel: 'haiku', subagentForce: true },
        codex: { model: 'gpt-5.4-mini', effort: 'low', subagentModel: 'gpt-5.4-mini', subagentEffort: 'low' },
        copilot: { model: 'gpt-5-mini', effort: 'low' },
        gemini: { model: 'gemini-2.5-flash' },
        agy: { effort: 'low' },
        amp: { effort: 'low' },
      },
    },
    {
      id: 'balanced',
      name: 'Balanced',
      builtin: true,
      agents: {
        claude: { model: 'sonnet', effort: 'medium', subagentModel: 'sonnet' },
        codex: { model: 'gpt-5.4', effort: 'medium', subagentModel: 'gpt-5.4-mini', subagentEffort: 'medium' },
        copilot: { effort: 'medium' },
        agy: { effort: 'medium' },
        amp: { effort: 'medium' },
      },
    },
    {
      id: 'max',
      name: 'Max',
      builtin: true,
      agents: { claude: { model: 'opus', effort: 'max' }, codex: { model: 'gpt-5.5', effort: 'max' }, copilot: { effort: 'max' }, agy: { effort: 'max' }, amp: { effort: 'max' } },
    },
  ],
  support: {
    claude: { model: 'flag', effort: 'flag', subagentModel: 'env', smallModel: 'env', subagents: 'file', subagentEfforts: true, subagentForce: true },
    codex: { model: 'flag', effort: 'flag', subagentModel: 'flag', subagentEffort: 'flag' },
    gemini: { model: 'flag', subagents: 'file' },
    agy: { model: 'flag', effort: 'flag', subagents: 'file' },
    opencode: { model: 'flag', smallModel: 'env', subagents: 'env' },
    amp: { effort: 'flag' },
    copilot: { model: 'flag', effort: 'flag' },
    cursor: { model: 'flag' },
    vibe: { model: 'env' },
    pi: { model: 'flag', effort: 'flag' },
    maki: { model: 'flag' },
  },
};

export const MOCK_SUBAGENTS: SubagentDef[] = [
  { agent: 'claude', name: 'code-reviewer', scope: 'project', path: `${HOME}/Documents/Github/work/overseer/.claude/agents/code-reviewer.md`, model: 'opus', effort: '' },
  { agent: 'claude', name: 'debug-specialist', scope: 'user', path: `${HOME}/.claude/agents/debug-specialist.md`, model: 'opus', effort: '' },
  { agent: 'claude', name: 'test-writer', scope: 'user', path: `${HOME}/.claude/agents/test-writer.md`, model: 'sonnet', effort: 'high' },
  { agent: 'gemini', name: 'researcher', scope: 'project', path: `${HOME}/Documents/Github/work/overseer/.gemini/agents/researcher.md`, model: 'gemini-2.5-flash', effort: '' },
  { agent: 'agy', name: 'security-reviewer', scope: 'user', path: `${HOME}/.gemini/config/agents/security-reviewer.md`, model: 'pro', effort: '' },
];

const modelOf = (raw: unknown): string => {
  if (raw == null) return '';
  if (typeof raw !== 'string') throw new DaemonError(400, 'model must be a string');
  const m = raw.trim();
  if (/^-|[\x00-\x1f\x7f-\x9f]/.test(m)) throw new DaemonError(400, `invalid model ${JSON.stringify(m)}: it cannot start with a dash`);
  return m;
};
const agentInfo = (id: string) => MOCK_AGENTS.find((a) => a.id === id);

export const MOCK_PROJECTS: Project[] = Object.entries(REPOS).map(([name, r]) => ({ path: r.path, name, repo: r.repo, defaultBranch: 'main' }));

interface Seed {
  id: string;
  agent: Agent;
  repo: string;
  branch: string;
  ticket?: string;
  title: string;
  goal: string;
  status: string;
  state: LocalLine['line']['state'];
  busy?: boolean;
  needsInput?: boolean;
  pr?: boolean;
  ago: number;
}

const SEEDS: Seed[] = [
  { id: 'ln_01', agent: 'claude', repo: 'webshop', branch: 'feat/proj-10844-docker-images', ticket: 'PROJ-10844', title: 'PROJ-10844 docker images multi-arch', goal: 'Build arm64 and amd64 images in one pipeline', status: 'Asking: push the arm64 tag to the staging registry too?', state: 'active', needsInput: true, ago: 1 },
  { id: 'ln_02', agent: 'codex', repo: 'webshop', branch: 'fix/proj-10851-stock-sync', ticket: 'PROJ-10851', title: 'PROJ-10851 stock sync retries', goal: 'Retry the stock sync on 503 with backoff', status: 'Permission needed: run make test', state: 'active', needsInput: true, ago: 3 },
  { id: 'ln_03', agent: 'claude', repo: 'overseer', branch: 'feat/term-resize', title: 'PTY resize debounce', goal: 'Debounce terminal resize events', status: 'Ready for review: 4 files changed', state: 'active', ago: 9 },
  { id: 'ln_04', agent: 'claude', repo: 'overseer', branch: 'feat/workspaces', title: 'Workspaces sidebar', goal: 'One project, multiple tabs inside', status: 'Running cargo test (212 passed so far)', state: 'active', busy: true, ago: 0 },
  { id: 'ln_05', agent: 'codex', repo: 'webshop', branch: 'refactor/proj-10802-orders', ticket: 'PROJ-10802', title: 'Orders service split', goal: 'Extract invoicing from the orders service', status: 'Editing src/invoicing/mod.rs', state: 'active', busy: true, ago: 0 },
  { id: 'ln_06', agent: 'gemini', repo: 'os-labs', branch: 'lab/scheduler', title: 'Scheduler lab report', goal: 'Compare round-robin and CFS on the lab traces', status: 'Reading traces/cfs.csv', state: 'active', busy: true, ago: 2 },
  { id: 'ln_07', agent: 'claude', repo: 'infra-lab', branch: 'feat/talos-node2', title: 'Talos OS installation on node2', goal: 'Install Talos on the node2 node and join the cluster', status: 'Claude finished', state: 'active', pr: true, ago: 35 },
  { id: 'ln_08', agent: 'codex', repo: 'webshop', branch: 'fix/proj-10819-vat', ticket: 'PROJ-10819', title: 'VAT rounding', goal: 'Round VAT per line, not per order', status: 'PR #212 open, review requested', state: 'idle', pr: true, ago: 70 },
  { id: 'ln_09', agent: 'claude', repo: 'overseer', branch: 'docs/user-guide', title: 'User guide pass', goal: 'Proofread the remote mode chapter', status: 'Done. Waiting for next instruction.', state: 'idle', ago: 48 },
  { id: 'ln_10', agent: 'copilot', repo: 'compilers', branch: 'feat/parser-recovery', title: 'Parser error recovery', goal: 'Recover after a missing semicolon', status: 'At prompt', state: 'idle', ago: 140 },
  { id: 'ln_11', agent: 'codex', repo: 'infra-lab', branch: 'feat/ceph-autoscale', title: 'Ceph pool autoscale', goal: 'Enable pg autoscale on the rbd pools', status: 'Held by you', state: 'held', ago: 300 },
  { id: 'ln_12', agent: 'claude', repo: 'webshop', branch: 'spike/graphql', title: 'GraphQL spike', goal: 'Evaluate async-graphql for the BFF', status: 'Process lost after reboot', state: 'held', ago: 1440 },
];

const SEED_NOTES: Record<string, string[]> = {
  ln_02: ['Ask Sam whether the backoff cap should be 30 s or 60 s', 'Do not merge before the stock team deploy on Thursday'],
};

function iso(minsAgo: number, now = Date.now()) {
  return new Date(now - minsAgo * MIN).toISOString();
}

function seedLines(now: number): LocalLine[] {
  return SEEDS.map((s, i) => ({
    line: {
      id: s.id,
      owner: 'alice',
      ticketKey: s.ticket ?? null,
      stationId: 'atlas',
      agent: s.agent,
      repo: REPOS[s.repo].repo,
      branch: s.branch,
      worktreePath: `/home/alice/worktrees/${s.repo}/${s.branch.replace('/', '-')}`,
      prUrl: s.pr ? `https://${REPOS[s.repo].repo}/pull/${80 + i * 11}` : null,
      state: s.state,
      lastActivityAt: iso(s.ago, now),
    },
    local: {
      pid: s.state === 'held' ? undefined : 4100 + i,
      busy: !!s.busy,
      needsInput: !!s.needsInput,
      subagents: 0,
      tasks: 0,
      title: s.title,
      heldReason: s.state === 'held' ? (s.ago > 600 ? 'lost' : 'user') : undefined,
      ...(NESTED_LINES[s.id] ? { workspaceId: NESTED_LINES[s.id] } : {}),
      ...(SEED_NOTES[s.id] ? { notes: SEED_NOTES[s.id].map((text, n) => ({ id: `note_${s.id}_${n}`, text, createdAt: iso(s.ago + 30, now), updatedAt: iso(s.ago + 30, now) })) } : {}),
    },
  }));
}

const SCRATCH = '/srv/scratch';
const SCRATCH_REPOS = ['scrapers', 'infra-notes', 'llm-evals'];

function scatteredLines(now: number): LocalLine[] {
  const agents: Agent[] = ['claude', 'codex', 'gemini'];
  return Array.from({ length: 18 }, (_, i) => {
    const repo = SCRATCH_REPOS[i % SCRATCH_REPOS.length];
    return {
      line: {
        id: `ln_s${String(i + 1).padStart(2, '0')}`,
        owner: 'alice',
        stationId: 'atlas',
        agent: agents[i % agents.length],
        repo: `local:${SCRATCH}/${repo}`,
        branch: `try/${repo}-${i + 1}`,
        worktreePath: `${SCRATCH}/${repo}/wt-${i + 1}`,
        state: 'idle',
        lastActivityAt: iso(60 * (6 + i * 7), now),
      },
      local: { title: `${repo} experiment ${i + 1}` },
    };
  });
}

const MOCK_MODELS: Partial<Record<Agent, [string, string, number, number, number, number]>> = {
  claude: ['claude-opus-5-5', 'claude-haiku-5-5', 4, 20, 0.2, 5],
  codex: ['gpt-5-codex', 'gpt-5-mini', 1.25, 10, 0.125, 0],
  gemini: ['gemini-2.5-pro', 'gemini-2.5-flash', 1.25, 10, 0.31, 0],
};

export function mockCost(agent: Agent, i: number): SessionCost | null {
  const m = MOCK_MODELS[agent];
  if (!m) return null;
  const [main, sub, pin, pout, pread, pwrite] = m;
  const k = 1 + (i % 4);
  const split = (n: number) => ({ input: 900 * n, cacheWrite: pwrite ? 40_000 * n : 0, cacheRead: 1_800_000 * n, output: 28_000 * n });
  const price = (t: ReturnType<typeof split>, f: number) => Math.round(((t.input * pin + t.cacheWrite * pwrite + t.cacheRead * pread + t.output * pout) / 1e6) * f * 10_000) / 10_000;
  const a = split(k);
  const b = split(k / 4);
  const models = [
    { model: main, ...a, cost: price(a, 1) },
    { model: sub, ...b, cost: price(b, 0.2) },
  ];
  const sum = (key: 'input' | 'cacheWrite' | 'cacheRead' | 'output') => a[key] + b[key];
  return {
    input: sum('input'),
    cacheWrite: sum('cacheWrite'),
    cacheRead: sum('cacheRead'),
    output: sum('output'),
    cost: Math.round((models[0].cost + models[1].cost) * 10_000) / 10_000,
    partial: false,
    model: main,
    effort: (['medium', 'high', 'xhigh', 'low'] as const)[i % 4],
    pricesAsOf: '2026-11-11',
    models,
    switches: i % 3 === 0 && pwrite ? [{ at: iso(30 + i), from: 'claude-sonnet-5-5', to: main, cacheWrite: 60_000, cost: 0.3 }] : [],
  };
}

function taskCost(c: SessionCost | null): TaskCost | null {
  if (!c) return null;
  return { input: c.input, cacheWrite: c.cacheWrite, cacheRead: c.cacheRead, output: c.output, cost: c.cost, partial: c.partial, sessions: 1, model: c.model, effort: c.effort };
}

function seedActivity(): Record<string, Activity> {
  const out: Record<string, Activity> = {};
  for (const s of SEEDS) {
    const running = !!s.busy;
    out[s.id] = {
      title: s.title,
      goal: s.goal,
      lineId: s.id,
      busy: running,
      status: s.state,
      needsInput: !!s.needsInput,
      workLog: [
        { kind: 'read', label: 'Read project layout', state: 'done', at: iso(s.ago + 12) },
        { kind: 'read', label: 'Read src/lib.rs', path: 'src/lib.rs', state: 'done', at: iso(s.ago + 10) },
        { kind: 'edit', label: 'Edit src/handlers.rs', path: 'src/handlers.rs', state: 'done', at: iso(s.ago + 6) },
        { kind: s.needsInput ? 'other' : 'bash', label: s.needsInput ? 'cargo check' : s.status, state: running ? 'running' : 'done', at: iso(s.ago + 1) },
      ],
      todos: [
        { text: 'Understand the current flow', state: 'completed' },
        { text: s.goal, state: running ? 'in_progress' : 'completed' },
        { text: 'Add tests', state: running ? 'pending' : 'completed' },
        { text: 'Update the changelog', state: 'pending' },
      ],
      editedFiles: ['src/handlers.rs', 'src/model.rs', 'tests/handlers.rs'],
      lastAssistantText: s.needsInput
        ? `${s.status} I can do either; the cap before shipping matches the spec in ${s.ticket ?? 'the ticket'}.`
        : `${s.status}.`,
      cost: mockCost(s.agent, SEEDS.indexOf(s)),
    };
  }
  return out;
}

const TASK_SEEDS: [string, string, string, TaskStatus, Agent, string, string?, string?][] = [
  ['Rate-limit the public search endpoint', 'Token bucket per API key, 429 with Retry-After.', 'webshop', 'pending', 'claude', 'opus'],
  ['Dark mode for the admin', 'Follow prefers-color-scheme, persist override.', 'webshop', 'pending', 'copilot', ''],
  ['Flaky checkout e2e', 'Stabilise the payment iframe wait in checkout.spec.ts.', 'webshop', 'pending', 'claude', 'sonnet', 'PROJ-10837'],
  ['Terraform drift report', 'Nightly plan on every workspace, post the diff.', 'infra-lab', 'auto', 'claude', 'sonnet'],
  ['Retry webhooks with jitter', 'Exponential backoff with full jitter, cap at 10 min.', 'overseer', 'auto', 'codex', 'gpt-5-codex'],
  ['Product image CDN migration', 'Move product images to the new bucket and rewrite URLs.', 'webshop', 'auto', 'gemini', 'gemini-2.5-pro', 'PROJ-10840'],
  ['Workspaces sidebar', 'One project, multiple tabs inside.', 'overseer', 'in_progress', 'claude', 'opus', undefined, 'ln_04'],
  ['Orders service split', 'Extract invoicing from the orders service.', 'webshop', 'in_progress', 'codex', 'gpt-5-codex', 'PROJ-10802', 'ln_05'],
  ['Scheduler lab report', 'Compare round-robin and CFS on the lab traces.', 'os-labs', 'in_progress', 'gemini', '', undefined, 'ln_06'],
  ['PTY resize debounce', 'Debounce terminal resize events to 50 ms.', 'overseer', 'in_testing', 'claude', 'sonnet', undefined, 'ln_03'],
  ['VAT rounding', 'Round VAT per line, not per order.', 'webshop', 'in_testing', 'codex', 'gpt-5-codex', 'PROJ-10819', 'ln_08'],
  ['Talos OS installation on node2', 'Install Talos on the node2 node and join the cluster.', 'infra-lab', 'merged', 'claude', '', undefined, 'ln_07'],
  ['User guide pass', 'Proofread the remote mode chapter.', 'overseer', 'completed', 'claude', 'haiku', undefined, 'ln_09'],
  ['Sentry release tagging', 'Tag releases with the git sha in CI.', 'webshop', 'merged', 'codex', 'o4-mini'],
];

function seedTasks(now: number): Task[] {
  const own: Task[] = TASK_SEEDS.map(([title, description, name, status, agent, model, ticketKey, lineId], i) => ({
    rank: TASK_SEEDS.slice(0, i).filter((x) => x[3] === status).length + 1,
    id: `tk_${String(i + 1).padStart(2, '0')}`,
    number: 101 + i,
    title,
    description,
    project: repoPath(name),
    status,
    agent,
    model,
    effort: agentInfo(agent)?.efforts.length ? (['medium', 'high', 'max', 'low'] as const)[i % 4] : 'high',
    station: 'atlas',
    ticketKey: ticketKey ?? null,
    lineId: lineId ?? null,
    termId: lineId ? `tm_${lineId}` : null,
    branch: lineId ? SEEDS.find((s) => s.id === lineId)?.branch : null,
    progress: isRunning(status) ? { done: 1 + (i % 3), total: 5, note: 'Implementing' } : status === 'in_testing' || status === 'merged' || status === 'completed' ? { done: 5, total: 5 } : null,
    ...(isUnstarted(status) ? {} : { cost: taskCost(mockCost(agent, lineId ? SEEDS.findIndex((s) => s.id === lineId) : i)), profile: (['economy', 'balanced', 'max'] as const)[i % 3] }),
    createdAt: iso(60 * 24 * (TASK_SEEDS.length - i) / 3, now),
    updatedAt: iso(30 - i, now),
  }));
  const quadrants: Record<string, [boolean, boolean]> = {
    tk_01: [true, true],
    tk_02: [false, false],
    tk_03: [false, true],
    tk_04: [false, true],
    tk_05: [true, false],
    tk_07: [true, true],
    tk_08: [false, true],
    tk_10: [true, false],
  };
  const deps: Record<string, string[]> = { tk_06: ['tk_08'], tk_03: ['tk_01', 'tk_02'] };
  for (const t of own) {
    const q = quadrants[t.id];
    if (q) [t.urgent, t.important] = q;
    t.dependsOn = deps[t.id] ?? [];
  }
  return own.concat(seedAgentTasks(now), seedDelegatedTasks(now), seedSessionTasks(now), seedQuorumTasks(now));
}

const AGENT_TASK_SEEDS: [string, string, string, boolean | null, boolean | null][] = [
  ['Restore flaky workspace test', 'workspaces.test.ts fails one run in ten: the restore order depends on a timer.', 'tk_07', false, true],
  ['Crash on empty folder name', 'Creating a folder with an empty name panics in the registry.', 'tk_08', true, true],
  ['Remove dead resize helper', 'term::resize_legacy has no callers left.', 'tk_07', false, false],
  ['Document the shared id type', 'The new id type in ids.rs has no doc comment or test.', 'tk_08', null, null],
];

const mockProofId = (task: string, n: number | string) => `PF${task}${n}`.replace(/[^A-Za-z0-9-]/g, '').slice(0, 40);

function seedAgentTasks(now: number): Task[] {
  return AGENT_TASK_SEEDS.map(([title, description, parentId, urgent, important], i): Task => ({
    id: `tk_a${i + 1}`,
    number: 118 + i,
    title,
    description,
    project: repoPath(parentId === 'tk_07' ? 'overseer' : 'webshop'),
    status: 'pending',
    agent: 'claude',
    model: 'sonnet',
    effort: 'medium',
    rank: 4 + i,
    station: 'atlas',
    origin: 'agent',
    parentId,
    ...(urgent === null ? {} : { urgent, important }),
    createdAt: iso(40 - i * 7, now),
    updatedAt: iso(40 - i * 7, now),
  }));
}

function seedDelegatedTasks(now: number): Task[] {
  const base = (id: string, n: number, title: string, agent: Agent, model: string, extra: Partial<Task>): Task => ({
    id,
    number: n,
    title,
    description: '',
    project: repoPath('overseer'),
    status: 'in_progress',
    agent,
    model,
    effort: 'medium',
    rank: 300 + n,
    station: 'atlas',
    origin: 'agent',
    parentId: 'tk_07',
    createdAt: iso(20, now),
    updatedAt: iso(3, now),
    ...extra,
  });
  return [
    base('tk_d1', 130, 'Sidebar drag tests', 'codex', 'gpt-5-codex', { progress: { done: 2, total: 4, note: 'Writing tests' }, cost: taskCost(mockCost('codex', 1)) }),
    base('tk_d2', 131, 'Review the sidebar markup', 'gemini', 'gemini-2.5-pro', { status: 'completed', cost: taskCost(mockCost('gemini', 2)) }),
  ];
}

function seedQuorumTasks(now: number): Task[] {
  const base = (id: string, n: number, title: string, agent: Agent, model: string, extra: Partial<Task>): Task => ({
    id,
    number: n,
    title,
    description: '',
    project: repoPath('webshop'),
    status: 'in_progress',
    agent,
    model,
    effort: 'medium',
    rank: 200 + n,
    station: 'atlas',
    createdAt: iso(50, now),
    updatedAt: iso(5, now),
    ...extra,
  });
  return [
    base('tk_q1', 122, 'Add CSV export to the orders page', 'claude', 'opus', {
      description: 'Split into the API endpoint, the UI button and the tests.',
      quorum: { workers: ['claude', 'codex', 'gemini'], reviewers: ['codex', 'gemini'] },
      progress: { done: 1, total: 3, note: 'Waiting for the reviewers' },
    }),
    base('tk_q2', 123, 'CSV export endpoint', 'codex', 'gpt-5-codex', {
      status: 'in_testing',
      origin: 'agent',
      parentId: 'tk_q1',
      votes: {
        round: 1,
        voters: 3,
        needed: 2,
        outcome: 'rejected',
        votes: [
          { from: 'tk_q3', number: 124, agent: 'gemini', role: 'reviewer', approve: false, reason: 'The endpoint loads every order in memory; stream the rows.' },
          { from: 'tk_q4', number: 125, agent: 'codex', role: 'reviewer', approve: true, reason: 'Tests cover the empty and the large export.' },
          { from: 'tk_q1', number: 122, agent: 'claude', role: 'orchestrator', approve: false, reason: 'Agree with the streaming remark.' },
        ],
      },
    }),
    base('tk_q3', 124, 'Review CSV export endpoint', 'gemini', '', { status: 'completed', origin: 'reviewer', parentId: 'tk_q2' }),
    base('tk_q4', 125, 'Review CSV export endpoint', 'codex', 'gpt-5-codex', { status: 'completed', origin: 'reviewer', parentId: 'tk_q2' }),
  ];
}

function seedMessages(tasks: Task[], now: number): TaskMessage[] {
  const num = (id: string) => tasks.find((t) => t.id === id);
  const from = (id: string) => ({ from: id, fromNumber: num(id)?.number, fromTitle: num(id)?.title });
  return [
    { id: 'msg_1', taskId: 'tk_07', ...from('tk_08'), body: 'I am about to edit src/workspace.rs for the shared id type. Which of us changes it?', createdAt: iso(26, now), delivered: true },
    { id: 'msg_2', taskId: 'tk_08', ...from('tk_07'), body: 'I own src/workspace.rs. Take the id type in src/ids.rs, I will rebase on it.', createdAt: iso(24, now), delivered: true },
    { id: 'msg_3', taskId: 'tk_07', from: null, body: 'Create a task for anything unrelated you find instead of fixing it here.', createdAt: iso(18, now), delivered: true },
  ];
}

function seedSessionTasks(now: number): Task[] {
  return SEEDS.filter((s) => s.id === 'ln_01' || s.id === 'ln_02').map((s, i): Task => ({
    id: `tk_s${i + 1}`,
    number: 101 + TASK_SEEDS.length + i,
    title: s.title,
    description: s.goal,
    project: repoPath(s.repo),
    status: 'in_progress' as const,
    agent: s.agent,
    model: s.agent === 'claude' ? 'claude-opus-5-5' : 'gpt-5-codex',
    effort: 'high' as const,
    rank: 100 + i,
    station: 'atlas',
    ticketKey: s.ticket ?? null,
    lineId: s.id,
    branch: s.branch,
    worktreePath: `${repoPath(s.repo)}/.claude/worktrees/${s.branch.split('/').pop()}`,
    origin: 'session' as const,
    badges: s.needsInput ? ['needs_input' as const] : [],
    progress: i === 0 ? { done: 2, total: 4, note: 'Push the arm64 tag' } : { done: 0, total: 0, note: 'Editing src/stock/sync.rs' },
    createdAt: iso(60 * 3, now),
    updatedAt: iso(s.ago, now),
  })).concat({
    id: 'tk_s3',
    number: 103 + TASK_SEEDS.length,
    title: 'New Claude Code session',
    description: '',
    project: repoPath('overseer'),
    status: 'in_progress',
    agent: 'claude',
    model: 'claude-opus-5-5',
    effort: 'high',
    rank: 102,
    station: 'atlas',
    ticketKey: null,
    lineId: 'ln_13',
    branch: 'main',
    origin: 'session',
    badges: ['needs_input'],
    progress: null,
    createdAt: iso(4, now),
    updatedAt: iso(2, now),
  });
}

function seedTerms(lines: LocalLine[], now: number): Term[] {
  const live = lines.filter((l) => (l.line.state === 'active' || !agentInfo(l.line.agent)?.sessions) && l.line.state !== 'held').slice(0, 8);
  const terms: Term[] = live.map((l) => ({
    id: `tm_${l.line.id}`,
    pid: (l.local?.pid ?? 0) + 1000,
    cwd: l.line.worktreePath ?? ROOT,
    cmd: [l.line.agent, '--resume', l.line.id],
    title: l.local?.title ?? l.line.id,
    cols: 120,
    rows: 32,
    createdAt: l.line.lastActivityAt,
    exited: false,
    lineId: l.line.id,
    agent: l.line.agent,
  }));
  terms.push({ id: 'tm_shell1', pid: 5200, cwd: `${HOME}/Documents/Github/work/overseer`, cmd: ['zsh'], title: 'zsh', cols: 120, rows: 32, createdAt: iso(20, now), exited: false, agent: 'shell' });
  terms.push({ id: 'tm_shell2', pid: 5201, cwd: HOME, cmd: ['zsh'], title: 'zsh', cols: 120, rows: 32, createdAt: iso(50, now), exited: false, agent: 'shell' });
  return terms;
}

const DIFF = `diff --git a/src/term.rs b/src/term.rs
index 3f2a1c0..9b7e4d2 100644
--- a/src/term.rs
+++ b/src/term.rs
@@ -12,14 +12,22 @@ use std::time::{Duration, Instant};
 pub struct Term {
     pty: Pty,
-    size: (u16, u16),
+    size: (u16, u16),
+    pending: Option<(u16, u16)>,
+    last_resize: Instant,
 }

 impl Term {
-    pub fn resize(&mut self, cols: u16, rows: u16) -> io::Result<()> {
-        self.pty.resize(cols, rows)
+    pub fn resize(&mut self, cols: u16, rows: u16) {
+        self.pending = Some((cols, rows));
+    }
+
+    pub fn flush_resize(&mut self) -> io::Result<()> {
+        if self.last_resize.elapsed() < Duration::from_millis(50) {
+            return Ok(());
+        }
+        let Some((cols, rows)) = self.pending.take() else { return Ok(()) };
+        self.last_resize = Instant::now();
+        self.pty.resize(cols, rows)
     }
 }
diff --git a/tests/term.rs b/tests/term.rs
index 1111111..2222222 100644
--- a/tests/term.rs
+++ b/tests/term.rs
@@ -40,3 +40,12 @@ fn spawns_shell() {
     assert!(t.pid() > 0);
 }
+
+#[test]
+fn resize_is_debounced() {
+    let mut t = Term::spawn(&["sh"]).unwrap();
+    t.resize(80, 24);
+    t.resize(100, 30);
+    t.flush_resize().unwrap();
+    assert_eq!(t.size(), (100, 30));
+}
`;

const FOLDER_SEEDS: [string, string, boolean][] = [
  ['f_uni', 'Uni', true],
  ['f_alice', 'alice', false],
  ['f_acme', 'acme', false],
];

const WS_SEEDS: [string, string, string, string | null, boolean, boolean, boolean?][] = [
  ['ws_compilers', 'compilers', repoPath('compilers'), 'f_uni', false, true],
  ['ws_oslabs', 'os-labs', repoPath('os-labs'), 'f_uni', false, true],
  ['ws_root', 'root', HOME, 'f_alice', false, false],
  ['ws_proxmox', 'infra-lab', repoPath('infra-lab'), 'f_alice', false, true],
  ['ws_webshop', 'webshop', repoPath('webshop'), 'f_acme', true, true],
  ['ws_overseer', 'overseer', repoPath('overseer'), 'f_acme', false, true],
  ['ws_thesis', 'thesis', `${HOME}/Documents/thesis`, 'f_alice', false, false, true],
];

const NESTED_SEEDS: [string, string, string, string, string | null, boolean][] = [
  ['ws_webshop_invoicing', 'Invoicing', `${repoPath('webshop')}/services/invoicing`, 'ws_webshop', repoPath('webshop'), false],
  ['ws_webshop_design', 'design-system', `${repoPath('webshop')}/vendor/design-system`, 'ws_webshop', null, true],
];
const NESTED_LINES: Record<string, string> = { ln_05: 'ws_webshop_invoicing' };

const DISCOVERABLE: Project[] = [{ path: `${HOME}/Documents/Github/perso/dotfiles`, name: 'dotfiles', repo: 'github.com/alice/dotfiles' }];

function seedWs(now: number): { workspaces: Workspace[]; folders: Folder[]; groups: Group[] } {
  const at = iso(60 * 24, now);
  return {
    folders: FOLDER_SEEDS.map(([id, name, collapsed], i) => ({ id, name, parentId: null, rank: i + 1, collapsed, createdAt: at, updatedAt: at })),
    workspaces: WS_SEEDS.map(([id, name, path, folderId, pinned, auto, missing], i): Workspace => ({
      id,
      name,
      path,
      station: 'atlas',
      kind: 'dir',
      cwd: null,
      folderId,
      pinned,
      archived: false,
      auto,
      rank: i + 1,
      tabs: [],
      notifyIdle: false,
      ...(missing ? { missing } : {}),
      createdAt: at,
      updatedAt: at,
    })).concat(
      NESTED_SEEDS.map(([id, name, path, parentId, cwd, auto], i): Workspace => ({
        id,
        name,
        path,
        station: 'atlas',
        kind: 'dir' as const,
        cwd,
        parentId,
        folderId: null,
        pinned: false,
        archived: false,
        auto,
        rank: WS_SEEDS.length + i + 1,
        tabs: [],
        notifyIdle: false,
        createdAt: at,
        updatedAt: at,
      })),
    ),
    groups: [
      { id: 'g_release', name: 'release 5.8', rank: 1, members: ['line:ln_01', 'line:ln_05', 'line:ln_08'], notifyIdle: false, createdAt: at, updatedAt: at },
      { id: 'g_infra', name: 'infra', rank: 2, members: ['line:ln_07', 'line:ln_11', 'line:ln_04'], notifyIdle: false, createdAt: at, updatedAt: at },
    ],
  };
}

const enc = new TextEncoder();

type WsKind = 'workspaces' | 'folders' | 'groups';

interface MockOptions {
  live?: boolean;
  scattered?: boolean;
  delayMs?: number;
  scale?: number;
  storm?: number;
  spaces?: number;
  platform?: PlatformInfo;
  switchboard?: boolean;
  acpChild?: boolean;
}

const urlNumber = (k: string) => (typeof location !== 'undefined' ? Number(new URLSearchParams(location.search).get(k)) || 0 : 0);

function scaledSpaces(n: number, now: number, rank: number): Workspace[] {
  const at = iso(60 * 24, now);
  return Array.from({ length: n }, (_, i): Workspace => ({
    id: `ws_s${i}`,
    name: `space ${i}`,
    path: `${HOME}/spaces/s${i}`,
    station: 'atlas',
    kind: 'dir',
    cwd: null,
    folderId: null,
    pinned: false,
    archived: false,
    auto: false,
    rank: rank + i + 1,
    tabs: [],
    notifyIdle: false,
    createdAt: at,
    updatedAt: at,
  }));
}

function scaledLines(n: number, now: number, spaces = 0): LocalLine[] {
  const agents: Agent[] = ['claude', 'codex', 'gemini'];
  const repos = Object.keys(REPOS);
  return Array.from({ length: n }, (_, i) => {
    const repo = repos[i % repos.length];
    const state = i % 7 === 0 ? 'held' : 'active';
    return {
      line: {
        id: `ln_x${i}`,
        owner: 'alice',
        stationId: 'atlas',
        agent: agents[i % agents.length],
        repo: REPOS[repo].repo,
        branch: `feat/scale-${i}`,
        worktreePath: `/home/alice/worktrees/${repo}/scale-${i}`,
        prUrl: i % 5 === 0 ? `https://${REPOS[repo].repo}/pull/${1000 + i}` : null,
        state,
        lastActivityAt: iso(i, now),
      },
      local: { pid: 9000 + i, busy: i % 3 === 0, needsInput: i % 11 === 0, title: `Scaled session ${i}`, ...(spaces ? { workspaceId: `ws_s${i % spaces}` } : {}) },
    };
  });
}

function scaledTasks(n: number, now: number): Task[] {
  const statuses = TASK_STATUSES;
  const repos = Object.keys(REPOS);
  return Array.from({ length: n }, (_, i) => ({
    id: `tk_x${i}`,
    number: 1000 + i,
    title: `Scaled task ${i}`,
    description: `Generated task ${i} for load testing.`,
    project: repoPath(repos[i % repos.length]),
    status: statuses[i % statuses.length],
    agent: 'claude',
    model: 'sonnet',
    effort: 'medium',
    rank: 1000 + i,
    station: 'atlas',
    ticketKey: null,
    lineId: null,
    termId: null,
    progress: null,
    createdAt: iso(i * 3, now),
    updatedAt: iso(i, now),
  }));
}

export const MOCK_SAVED_HOSTS: SavedHost[] = [
  { id: 'h1', label: 'Workstation', host: 'alice-workstation.lan', port: 22, user: 'alice', auth: 'key', rememberPassword: false },
  {
    id: 'h2',
    label: 'GPU box',
    host: '10.0.4.30',
    port: 22,
    user: 'alice',
    jump: { host: 'bastion.example.com', port: 22, user: 'alice' },
    auth: 'key',
    rememberPassword: false,
  },
];

const MOCK_PNG = 'iVBORw0KGgoAAAANSUhEUgAAADAAAAAwCAIAAADYYG7QAAAQI0lEQVR42hXYq7pFUBSA0V0URVEURVEURVEURVEURVEURVEURVEURVEURfmLoiiKoiiKoniJ43iC8Vnz/vv9EH6IP6Qf8g/lh/pD+6H/MH6YP6wf9g/nh/vD++H/CH6EP6If8Y/kR/oj+5H/KH6UP6of9Y/mR/uj+9H/GH6MP6Yf/Jh/LD/WH9uP/cfx4/xx/bh/PD/eH7+fgCAgCkgCsoAioApoArqAIWAKWAK2gCPgCngCvkAgEApEArFAIpAKZAK5QCFQClQCtUAj0Ap0Ar3AIDAKTAIIzAKLwCqwCewCh8ApcAncAo/AK3wgEUFEFJFEZBFFRBXRRHQRQ8QUsURsEUfEFfFEfJFAJBSJRGKRRCQVyURykUKkFKlEapFGpBXpRHqRQWQUmUQQmUUWkVVkE9lFDpFT5BK5RR6RV/xAEoKEKCFJyBKKhCqhSegShoQpYUnYEo6EK+FJ+BKBRCgRScQSiUQqkUnkEoVEKVFJ1BKNRCvRSfQSg8QoMUkgMUssEqvEJrFLHBKnxCVxSzwSr/SBZAQZUUaSkWUUGVVGk9FlDBlTxpKxZRwZV8aT8WUCmVAmkollEplUJpPJZQqZUqaSqWUamVamk+llBplRZpJBZpZZZFaZTWaXOWROmUvmlnlkXvkDKQgKooKkICsoCqqCpqArGAqmgqVgKzgKroKn4CsECqFCpBArJAqpQqaQKxQKpUKlUCs0Cq1Cp9ArDAqjwqSAwqywKKwKm8KucCicCpfCrfAovMoHUhFURBVJRVZRVFQVTUVXMVRMFUvFVnFUXBVPxVcJVEKVSCVWSVRSlUwlVylUSpVKpVZpVFqVTqVXGVRGlUkFlVllUVlVNpVd5VA5VS6VW+VRedUPpCFoiBqShqyhaKgamoauYWiYGpaGreFouBqehq8RaIQakUaskWikGplGrlFolBqVRq3RaLQanUavMWiMGpMGGrPGorFqbBq7xqFxalwat8aj8WofSEfQEXUkHVlH0VF1NB1dx9AxdSwdW8fRcXU8HV8n0Al1Ip1YJ9FJdTKdXKfQKXUqnVqn0Wl1Op1eZ9AZdSYddGadRWfV2XR2nUPn1Ll0bp1H59U/kIFgIBpIBrKBYqAaaAa6gWFgGlgGtoFj4Bp4Br5BYBAaRAaxQWKQGmQGuUFhUBpUBrVBY9AadAa9wWAwGkwGGMwGi8FqsBnsBofBaXAZ3AaPwWt8IBPBRDSRTGQTxUQ10Ux0E8PENLFMbBPHxDXxTHyTwCQ0iUxik8QkNclMcpPCpDSpTGqTxqQ16Ux6k8FkNJlMMJlNFpPVZDPZTQ6T0+QyuU0ek9f8QBaChWghWcgWioVqoVnoFoaFaWFZ2BaOhWvhWfgWgUVoEVnEFolFapFZ5BaFRWlRWdQWjUVr0Vn0FoPFaDFZYDFbLBarxWaxWxwWp8VlcVs8Fq/1gWwEG9FGspFtFBvVRrPRbQwb08aysW0cG9fGs/FtApvQJrKJbRKb1CazyW0Km9KmsqltGpvWprPpbQab0WaywWa2WWxWm81mtzlsTpvL5rZ5bF77AzkIDqKD5CA7KA6qg+agOxgOpoPlYDs4Dq6D5+A7BA6hQ+QQOyQOqUPmkDsUDqVD5VA7NA6tQ+fQOwwOo8PkgMPssDisDpvD7nA4nA6Xw+3wOLzOB3IRXEQXyUV2UVxUF81FdzFcTBfLxXZxXFwXz8V3CVxCl8gldklcUpfMJXcpXEqXyqV2aVxal86ldxlcRpfJBZfZZXFZXTaX3eVwOV0ul9vlcXndD+QheIgekofsoXioHpqH7mF4mB6Wh+3heLgenofvEXiEHpFH7JF4pB6ZR+5ReJQelUft0Xi0Hp1H7zF4jB6TBx6zx+Kxemweu8fhcXpcHrfH4/F6H8hH8BF9JB/ZR/FRfTQf3cfwMX0sH9vH8XF9PB/fJ/AJfSKf2CfxSX0yn9yn8Cl9Kp/ap/FpfTqf3mfwGX0mH3xmn8Vn9dl8dp/D5/S5fG6fx+f1P1CAECAGSAFygBKgBmgBeoARYAZYAXaAE+AGeAF+QBAQBkQBcUASkAZkAXlAEVAGVAF1QBPQBnQBfcAQMAZMAQTMAUvAGrAF7AFHwBlwBdwBT8AbfKAQIUQMkULkECVEDdFC9BAjxAyxQuwQJ8QN8UL8kCAkDIlC4pAkJA3JQvKQIqQMqULqkCakDelC+pAhZAyZQgiZQ5aQNWQL2UOOkDPkCrlDnpA3/EARQoQYIUXIEUqEGqFF6BFGhBlhRdgRToQb4UX4EUFEGBFFxBFJRBqRReQRRUQZUUXUEU1EG9FF9BFDxBgxRRAxRywRa8QWsUccEWfEFXFHPBFv9IFihBgxRoqRY5QYNUaL0WOMGDPGirFjnBg3xovxY4KYMCaKiWOSmDQmi8ljipgypoqpY5qYNqaL6WOGmDFmiiFmjlli1pgtZo85Ys6YK+aOeWLe+AMlCAligpQgJygJaoKWoCcYCWaClWAnOAlugpfgJwQJYUKUECckCWlClpAnFAllQpVQJzQJbUKX0CcMCWPClEDCnLAkrAlbwp5wJJwJV8Kd8CS8yQdKEVLEFClFTlFS1BQtRU8xUswUK8VOcVLcFC/FTwlSwpQoJU5JUtKULCVPKVLKlCqlTmlS2pQupU8ZUsaUKYWUOWVJWVO2lD3lSDlTrpQ75Ul50w+UIWSIGVKGnKFkqBlahp5hZJgZVoad4WS4GV6GnxFkhBlRRpyRZKQZWUaeUWSUGVVGndFktBldRp8xZIwZUwYZc8aSsWZsGXvGkXFmXBl3xpPxZh8oR8gRc6QcOUfJUXO0HD3HyDFzrBw7x8lxc7wcPyfICXOinDgnyUlzspw8p8gpc6qcOqfJaXO6nD5nyBlzphxy5pwlZ83ZcvacI+fMuXLunCfnzT9QgVAgFkgFcoFSoBZoBXqBUWAWWAV2gVPgFngFfkFQEBZEBXFBUpAWZAV5QVFQFlQFdUFT0BZ0BX3BUDAWTAUUzAVLwVqwFewFR8FZcBXcBU/BW3ygEqFELJFK5BKlRC3RSvQSo8QssUrsEqfELfFK/JKgJCyJSuKSpCQtyUrykqKkLKlK6pKmpC3pSvqSoWQsmUoomUuWkrVkK9lLjpKz5Cq5S56St/xAFUKFWCFVyBVKhVqhVegVRoVZYVXYFU6FW+FV+BVBRVgRVcQVSUVakVXkFUVFWVFV1BVNRVvRVfQVQ8VYMVVQMVcsFWvFVrFXHBVnxVVxVzwVb/WBaoQasUaqkWuUGrVGq9FrjBqzxqqxa5wat8ar8WuCmrAmqolrkpq0JqvJa4qasqaqqWuamramq+lrhpqxZqqhZq5ZataarWavOWrOmqvmrnlq3voDNQgNYoPUIDcoDWqD1qA3GA1mg9VgNzgNboPX4DcEDWFD1BA3JA1pQ9aQNxQNZUPVUDc0DW1D19A3DA1jw9RAw9ywNKwNW8PecDScDVfD3fA0vM0HahFaxBapRW5RWtQWrUVvMVrMFqvFbnFa3BavxW8JWsKWqCVuSVrSlqwlbylaypaqpW5pWtqWrqVvGVrGlqmFlrllaVlbtpa95Wg5W66Wu+VpedsP1CF0iB1Sh9yhdKgdWofeYXSYHVaH3eF0uB1eh98RdIQdUUfckXSkHVlH3lF0lB1VR93RdLQdXUffMXSMHVMHHXPH0rF2bB17x9Fxdlwdd8fT8XYfqEfoEXukHrlH6VF7tB69x+gxe6weu8fpcXu8Hr8n6Al7op64J+lJe7KevKfoKXuqnrqn6Wl7up6+Z+gZe6YeeuaepWft2Xr2nqPn7Ll67p6n5+0/0IAwIA5IA/KAMqAOaAP6gDFgDlgD9oAz4A54A/5AMBAORAPxQDKQDmQD+UAxUA5UA/VAM9AOdAP9wDAwDkwDDMwDy8A6sA3sA8fAOXAN3APPwDt8oBFhRByRRuQRZUQd0Ub0EWPEHLFG7BFnxB3xRvyRYCQciUbikWQkHclG8pFipBypRuqRZqQd6Ub6kWFkHJlGGJlHlpF1ZBvZR46Rc+QauUeekXf8QBPChDghTcgTyoQ6oU3oE8aEOWFN2BPOhDvhTfgTwUQ4EU3EE8lEOpFN5BPFRDlRTdQTzUQ70U30E8PEODFNMDFPLBPrxDaxTxwT58Q1cU88E+/0gf4PbYj/xyTk/4MJ6v9R4FvDv8X3WzW/5e5bp74F5lsZviH9G4u/QfQb/b5h6xtvvoHia+Ff0/za1NcYvlL8Fb+v3HwJ/qXUF8Rf2HwP9f2aD/P/zbDAChvscMAJF9zwwMsHmhFmxBlpRp5RZtQZbUafMWbMGWvGnnFm3Blvxp8JZsKZaCaeSWbSmWwmnylmyplqpp5pZtqZbqafGWbGmWn+58wzy8w6s83sM8fMOXPN3DPPzDt/oAVhQVyQFuQFZUFd0Bb0BWPBXLAW7AVnwV3wFvyFYCFciBbihWQhXcgW8oVioVyoFuqFZqFd6Bb6hWFhXJiW/58zLywL68K2sC8cC+fCtXAvPAvv8oFWhBVxRVqRV5QVdUVb0VeMFXPFWrFXnBV3xVvxV4KVcCVaiVeSlXQlW8lXipVypVqpV5qVdqVb6VeGlXFlWv+fal5ZVtaVbWVfOVbOlWvlXnlW3vUDbQgb4oa0IW8oG+qGtqFvGBvmhrVhbzgb7oa34W8EG+FGtBFvJBvpRraRbxQb5Ua1UW80G+1Gt9FvDBvjxrT9B868sWysG9vGvnFsnBvXxr3xbLzbB9oRdsQdaUfeUXbUHW1H3zF2zB1rx95xdtwdb8ffCXbCnWgn3kl20p1sJ98pdsqdaqfeaXbanW6n3xl2xp1p/w/jeWfZWXe2nX3n2Dl3rp1759l59w90IByIB9KBfKAcqAfagX5gHJgH1oF94By4B96BfxAchAfRQXyQHKQH2UF+UByUB9VBfdActAfdQX8wHIwH0/GfVPPBcrAebAf7wXFwHlwH98Fz8B4f6EQ4EU+kE/lEOVFPtBP9xDgxT6wT+8Q5cU+8E/8kOAlPopP4JDlJT7KT/KQ4KU+qk/qkOWlPupP+ZDgZT6bzP8Xnk+VkPdlO9pPj5Dy5Tu6T5+Q9P9CFcCFeSBfyhXKhXmgX+oVxYV5YF/aFc+FeeBf+RXARXkQX8UVykV5kF/lFcVFeVBf1RXPRXnQX/cVwMV5M13/BmS+Wi/Viu9gvjovz4rq4L56L9/pAN8KNeCPdyDfKjXqj3eg3xo15Y93YN86Ne+Pd+DfBTXgT3cQ3yU16k93kN8VNeVPd1DfNTXvT3fQ3w814M93/5W++WW7Wm+1mvzluzpvr5r55bt77Az0ID+KD9CA/KA/qg/agPxgP5oP1YD84D+6D9+A/BA/hQ/QQPyQP6UP2kD8UD+VD9VA/NA/tQ/fQPwwP48P0/Bfj+WF5WB+2h/3heDgfrof74Xl4nw/0IryIL9KL/KK8qC/ai/5ivJgv1ov94ry4L96L/xK8hC/RS/ySvKQv2Uv+UryUL9VL/dK8tC/dS/8yvIwv0/vfGuaX5WV92V72l+PlfLle7pfn5X35AzaUl9O/q6vnAAAAAElFTkSuQmCC';

const utf8 = (s: string) => new TextEncoder().encode(s).buffer as ArrayBuffer;

function mockSvg(file: string): string {
  const name = file.slice(file.lastIndexOf('/') + 1).replace(/[<&]/g, '');
  return `<svg xmlns="http://www.w3.org/2000/svg" width="640" height="400" viewBox="0 0 640 400"><defs><linearGradient id="g" x1="0" y1="0" x2="1" y2="1"><stop offset="0" stop-color="#6366f1"/><stop offset="1" stop-color="#14b8a6"/></linearGradient></defs><rect width="640" height="400" fill="url(#g)"/><circle cx="500" cy="110" r="60" fill="#fde68a"/><path d="M0 400 L200 220 L330 330 L440 250 L640 400Z" fill="#0f172a" opacity=".55"/><text x="32" y="60" font-family="sans-serif" font-size="28" fill="#fff">${name}</text></svg>`;
}

const ROTATE_KINDS = ['mldsa44-ed25519', 'rsa-3072', 'rsa-4096', 'ecdsa-p384', 'ed25519'];
const KEY_TYPE: Record<string, string> = {
  'mldsa44-ed25519': 'ssh-mldsa44-ed25519',
  'rsa-3072': 'ssh-rsa',
  'rsa-4096': 'ssh-rsa',
  'ecdsa-p384': 'ecdsa-sha2-nistp384',
  ed25519: 'ssh-ed25519',
};
const isMldsa = (kind: string) => kind.startsWith('mldsa');

function mockKeyInfo(kind: string, gen: number): KeyInfo {
  const filler = isMldsa(kind) ? 'Zq8Lm3vN1b8KQ2xXo3c1Q9cB5n0yq8l7s9WbT4fK9mZ3Jm0d'.repeat(60) : 'K9mZ3Jm0d3vN1b8KQ2xXo3c1Q9cB5n0yq8l7s9WbT4f';
  return {
    publicKey: `${KEY_TYPE[kind] ?? 'ssh-ed25519'} AAAAB3Nza${kind.replace(/\W/g, '')}Mock${gen}${filler} overseer-android`,
    fingerprint: `SHA256:4n2bq0Y8m3HkqJcV9wZ1sX7pT6rLdE5uA0fG2hN8i${gen}${kind.replace(/\W/g, '').slice(0, 3)}`,
    kind,
    weak: kind === 'ed25519' || kind === 'ecdsa-p256',
  };
}

function installCommand(keys: KeyInfo[]): string {
  const adds = keys.map((k) => `(grep -qxF '${k.publicKey}' ~/.ssh/authorized_keys || echo '${k.publicKey}' >> ~/.ssh/authorized_keys)`);
  return ['mkdir -p ~/.ssh && chmod 700 ~/.ssh && touch ~/.ssh/authorized_keys && chmod 600 ~/.ssh/authorized_keys', ...adds].join(' && ');
}

function mockDeviceKey(kind: string, gen: number, previous: KeyInfo[] = []): DeviceKey {
  const keys = [mockKeyInfo(kind, gen)];
  if (isMldsa(kind)) keys.push(mockKeyInfo('rsa-3072', gen));
  return { kind, weak: keys[0].weak, publicKey: keys[0].publicKey, fingerprint: keys[0].fingerprint, installCommand: installCommand(keys), keys, previous, hosts: [] };
}

const ASKING = 'the agent is waiting for your answer: answer it in its terminal first';
const PRIVATE_REPO = 'the repository is private, so images pushed to a branch would not show in the pull request; the proof stays text only';

export class MockDaemon implements DaemonClient {
  readonly kind = 'mock' as const;
  lines: LocalLine[];
  terms: Term[];
  tasks: Task[];
  autoOrganize = false;
  agentTasks = true;
  autoConcurrencyValue = 2;
  lidPower = { enabled: false, active: false, supported: true, error: null as string | null };
  autoApprove: Record<string, boolean> = Object.fromEntries(Object.keys(AUTO_APPROVE_ARGS).map((id) => [id, true]));
  messages: TaskMessage[];
  proofs = new Map<string, { meta: Proof; data: string }[]>();
  proofImagesInPr = false;
  private publishedProofs = new Set<string>();
  proofRepoPrivate = false;
  proofPublishError: string | null = null;
  proofSeq = 0;
  proofFiles: Record<string, number> = { '/tmp/e2e/run.png': 48_000, '/tmp/e2e/clip.webm': 3_000_000, '/tmp/e2e/empty.png': 0, '/tmp/e2e/huge.png': 9_000_000 };
  proofListening = ['localhost:5173', 'localhost:3000', '127.0.0.1:5173'];
  activity: Record<string, Activity>;
  projects: Project[] = structuredClone(MOCK_PROJECTS);
  taskSources: (TaskSource & { project: string })[] = [];
  agents: AgentInfo[] = structuredClone(MOCK_AGENTS);
  hooks: HooksStatus = mockHooks();
  switchboard: SwitchboardStatus = { found: false, dir: null, imported: false, running: false, sessions: 0, tasks: 0, workspaces: 0, hooks: false, settings: {} };
  statusline = { path: '~/.claude/settings.json', installed: false, command: '~/.claude/statusline.sh' as string | null };
  profileStore: ProfilesStore = structuredClone(MOCK_PROFILES);
  git = new MockGit(this);
  scm = new MockScm(this, (wt) => this.git.projectOf(wt) ?? wt, (p, rev) => this.git.hasCommit(p, rev));
  workspaces: Workspace[];
  folders: Folder[];
  groups: Group[];
  queued: { id: string; target: string; text: string; at: number }[] = [];
  delivered: { target: string; text: string }[] = [];
  private subs = new Set<(e: DaemonEvent) => void>();
  ext = new MockExtensions((t, d) => this.emit(t, d));
  review = new MockReview((t, d) => this.emit(t, d), () => ({ lines: this.lines, tasks: this.tasks }));
  acp = new MockAcp(undefined, undefined, (t, d) => this.emit(t, d));
  private seq = 0;
  private timers: ReturnType<typeof setInterval>[] = [];
  private live: boolean;
  private delayMs: number;
  private target: HostTarget = { kind: 'local', label: 'Local' };
  private portWatchers = new Set<(s: PortsState) => void>();
  private portTimers: ReturnType<typeof setTimeout>[] = [];
  portConfig: PortSettings = { autoForward: true, ignore: [22], localhostOnly: true };
  detected: Port[] = [];
  forwards: Forward[] = [];
  private unforwarded = new Set<number>();
  private prompts = new Map<number, (answer: string | null) => void>();
  private promptSeq = 0;
  hosts: SavedHost[] = structuredClone(MOCK_SAVED_HOSTS);
  private trusted = new Set<string>(['h1']);
  private devicePlatform: PlatformInfo | undefined;
  private sinks = new Map<string, (s: string) => void>();

  constructor(opts: MockOptions = {}) {
    const now = Date.now();
    const scattered = opts.scattered ?? (typeof location !== 'undefined' && new URLSearchParams(location.search).has('scattered'));
    const scale = opts.scale ?? urlNumber('scale');
    const spaces = opts.spaces ?? urlNumber('spaces');
    this.storm = opts.storm ?? urlNumber('storm');
    this.lines = [...seedLines(now), ...(scattered ? scatteredLines(now) : []), ...scaledLines(scale, now, spaces)];
    this.terms = seedTerms(this.lines, now);
    if (scale) this.terms.push(...this.lines.slice(-scale).filter((l) => l.line.state === 'active').map((l, i) => ({ id: `tm_${l.line.id}`, pid: 20000 + i, cwd: l.line.worktreePath ?? ROOT, cmd: [l.line.agent], title: l.local?.title ?? l.line.id, cols: 120, rows: 32, createdAt: l.line.lastActivityAt, exited: false, lineId: l.line.id, agent: l.line.agent })));
    this.detected = seedPorts(this.terms);
    this.tasks = [...seedTasks(now), ...scaledTasks(scale, now)];
    this.messages = seedMessages(this.tasks, now);
    for (const t of this.tasks.filter((x) => x.status === 'in_testing').slice(0, 2)) this.seedProofs(t, now);
    this.activity = seedActivity();
    ({ workspaces: this.workspaces, folders: this.folders, groups: this.groups } = seedWs(now));
    this.workspaces.push(...scaledSpaces(spaces, now, this.workspaces.length));
    this.live = opts.live ?? true;
    if (opts.switchboard ?? (typeof location !== 'undefined' && new URLSearchParams(location.search).has('switchboard')))
      this.switchboard = { found: true, dir: '/home/dev/.switchboard', imported: false, running: true, sessions: 12, tasks: 4, workspaces: 3, hooks: true, settings: { 'overseer.mockImported': '1' } };
    if (opts.acpChild ?? (typeof location !== 'undefined' && new URLSearchParams(location.search).has('acpchild'))) {
      const kid = this.acp.route('POST', '/v1/acp/sessions', new URLSearchParams(), { agent: 'goose', cwd: repoPath('overseer'), text: 'Port the parser' }) as { id: string };
      this.acp.delegate(kid.id, 'tk_07');
    }
    this.delayMs = opts.delayMs ?? 300;
    this.devicePlatform = opts.platform;
  }

  emit(type: EventType, data: unknown) {
    const e: DaemonEvent = { id: String(++this.seq), type, at: new Date().toISOString(), data };
    for (const s of this.subs) s(e);
  }

  async request<T>(method: string, path: string, body?: any): Promise<T> {
    await lag(`${method} ${path}`);
    if (body !== undefined) {
      const json = JSON.stringify(body);
      if (json.length * 3 > 1 << 20 && new TextEncoder().encode(json).length > 1 << 20) {
        throw new DaemonError(413, DAEMON_ERRORS.bodyTooLarge.text);
      }
    }
    return this.route(method, path, body) as T;
  }

  private switchboardRoute(method: string): unknown {
    const s = this.switchboard;
    if (method === 'GET') return structuredClone(s);
    if (method !== 'POST') throw new DaemonError(404, `no route ${method} /v1/import/switchboard`);
    if (!s.found) throw new DaemonError(404, 'no switchboard data found');
    this.switchboard = { ...s, imported: true, running: false };
    return { imported: true, sessions: s.sessions, tasks: s.tasks, workspaces: s.workspaces, stopped: s.running, hooks: s.hooks };
  }

  private route(method: string, fullPath: string, body: any): unknown {
    const [path, qs = ''] = fullPath.split('?');
    const m = (re: RegExp) => path.match(re);
    let r: RegExpMatchArray | null;
    if (path.startsWith('/v1/review')) return this.review.route(method, fullPath, body);
    if (path.startsWith('/v1/acp/')) {
      const a = this.acp.route(method, path, new URLSearchParams(qs), body);
      if (a !== undefined) return a;
    }
    if (path.startsWith('/v1/extensions')) {
      const x = this.ext.route(method, path, body);
      if (x !== undefined) return x;
    }
    if (method === 'GET' && path === '/v1/system') return mockSystem(qs);
    if (method === 'GET' && path === '/v1/usage') return mockUsage(qs);
    if (method === 'GET' && path === '/v1/fs/dirs') return mockDirs(new URLSearchParams(qs));
    if (method === 'GET' && path === '/v1/usage/statusline') return { ...this.statusline };
    if (method === 'POST' && (path === '/v1/usage/statusline/install' || path === '/v1/usage/statusline/uninstall')) {
      const on = path.endsWith('/install');
      const changed = this.statusline.installed !== on;
      this.statusline.installed = on;
      return { ...this.statusline, changed, backup: changed ? '~/.claude/settings.json.bak-202610300000' : null };
    }
    if (method === 'GET' && path === '/v1/version') return { version: '0.2.0', commit: 'mock', os: 'linux', arch: 'x86_64', protocol: 1, upgrading: false };
    if (method === 'GET' && path === '/v1/status') return { stationId: 'atlas', version: '0.2.0', activeCount: 7, idleCount: 3, heldCount: 2 };
    if (method === 'GET' && path === '/v1/lines') return structuredClone(this.lines);
    if (method === 'GET' && path === '/v1/terms') return structuredClone(this.terms);
    if (method === 'GET' && path === '/v1/tasks') return structuredClone(this.tasks);
    if (method === 'GET' && path === '/v1/projects') return structuredClone(this.projects);
    if (method === 'POST' && path === '/v1/projects') return this.createProject(body);
    if (method === 'POST' && path === '/v1/projects/discover') return this.discover();
    if (method === 'GET' && path === '/v1/projects/sources') return this.sourcesOf(new URLSearchParams(qs).get('project') ?? '');
    if (method === 'POST' && path === '/v1/projects/sources') return this.addSource(body);
    if (method === 'DELETE' && path.startsWith('/v1/projects/sources/')) return this.removeSource(decodeURIComponent(path.slice('/v1/projects/sources/'.length)));
    if (method === 'GET' && path === '/v1/projects/items') return this.sourceItems(new URLSearchParams(qs).get('project') ?? '');
    if (method === 'GET' && path === '/v1/agents') return structuredClone(this.agents);
    if (method === 'POST' && path === '/v1/agents/rescan') return this.rescanAgents();
    if (method === 'GET' && path === '/v1/agents/settings') return { autoApprove: structuredClone(this.autoApprove) };
    if (method === 'PUT' && path === '/v1/agents/settings') {
      if (typeof body?.agent !== 'string' || typeof body?.autoApprove !== 'boolean') throw new DaemonError(400, 'agent and autoApprove are required');
      if (!(body.agent in this.autoApprove)) throw new DaemonError(400, `auto approval is not configurable for agent ${body.agent}`);
      this.autoApprove[body.agent] = body.autoApprove;
      return { autoApprove: structuredClone(this.autoApprove) };
    }
    if (method === 'GET' && path === '/v1/hooks/status') return structuredClone(this.hooks);
    if (path === '/v1/import/switchboard') return this.switchboardRoute(method);
    if (method === 'POST' && path === '/v1/uninstall') return this.uninstallRoute(body);
    if (path === '/v1/lifecycle' && (method === 'GET' || method === 'PATCH')) return this.lifecycleRoute(method, body);
    if (method === 'POST' && (path === '/v1/hooks/install' || path === '/v1/hooks/uninstall')) {
      const on = path.endsWith('/install');
      const want: string[] | undefined = body?.agents;
      const results: HookResult[] = [];
      for (const a of this.hooks.agents) {
        if (a.mechanism === 'polling' || (want && !want.includes(a.agent))) continue;
        const changed = a.installed !== on && (a.configured || !on);
        if (body?.dryRun !== false) {
          results.push({ agent: a.agent, path: a.path ?? '', changed, written: false, diff: changed ? `+ ${a.agent} hooks` : '' });
          continue;
        }
        if (changed) a.installed = a.current = on;
        results.push({ agent: a.agent, path: a.path ?? '', changed, written: changed, diff: '', ...(a.agent === 'codex' && changed && on ? { note: 'open codex and accept the hooks prompt' } : {}) });
      }
      return { dryRun: body?.dryRun !== false, results };
    }
    if (method === 'GET' && path === '/v1/profiles') return structuredClone(this.profileStore);
    if (method === 'PUT' && path === '/v1/profiles') return this.saveProfiles(body);
    if (method === 'GET' && path === '/v1/profiles/subagents') return { subagents: structuredClone(MOCK_SUBAGENTS) };
    if (method === 'POST' && path === '/v1/profiles/apply-files') return this.applyFiles(body);
    if (method === 'GET' && path === '/v1/env') return { path: '/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin', source: 'login-shell' };
    if (method === 'POST' && path === '/v1/uploads') return this.storeUpload(new URLSearchParams(qs).get('name') ?? '', 0);
    if (method === 'POST' && path === '/v1/terms') return this.createTerm(body);
    if (method === 'POST' && path === '/v1/feedback/start') {
      this.feedbackAttachments(body.attachments);
      return { term: this.createTerm({ agent: body.agent, cwd: body.cwd ?? '/tmp/feedback', title: 'Feedback' }) };
    }
    if (method === 'GET' && path === '/v1/github/review-requests') return mockReviewRequests();
    if ((r = m(/^\/v1\/github\/review-requests\/([^/]+)\/([^/]+)\/(\d+)\/review$/)) && method === 'POST') {
      const project = this.projects[0]?.path ?? '/tmp/review';
      const term = this.createTerm({ agent: body.agent, cwd: project, worktree: { branch: `review/pr-${r[3]}` }, title: `PR #${r[3]} ${r[1]}/${r[2]}` });
      return { term, worktree: term.cwd, project, branch: `review/pr-${r[3]}` };
    }
    if (method === 'POST' && path === '/v1/feedback/direct') {
      this.feedbackAttachments(body.attachments);
      return { url: `https://github.com/${body.repo}/issues/1`, labelled: true };
    }
    if (method === 'POST' && path === '/v1/tasks') return this.createTask(body);
    if ((r = m(/^\/v1\/lines\/([^/]+)\/chat\/agents\/([^/]+)$/))) return this.agentChat(decodeURIComponent(r[1]), decodeURIComponent(r[2]), new URLSearchParams(qs));
    if ((r = m(/^\/v1\/lines\/([^/]+)\/(chat|screen|keys|commands)$/))) return this.chatRoute(decodeURIComponent(r[1]), r[2], new URLSearchParams(qs), body);
    if (method === 'PUT' && (r = m(/^\/v1\/(lines|terms)\/([^/]+)\/workspace$/))) return this.assignWorkspace(r[1], decodeURIComponent(r[2]), body);
    if (method === 'DELETE' && (r = m(/^\/v1\/lines\/([^/]+)\/hold$/))) return this.cancelHold(decodeURIComponent(r[1]));
    if ((r = m(/^\/v1\/lines\/([^/]+)\/notes(?:\/([^/]+))?$/))) return this.notesRoute(method, decodeURIComponent(r[1]), r[2] && decodeURIComponent(r[2]), body);
    if ((r = m(/^\/v1\/lines\/([^/]+)\/(activity|diff|hold|close|resume|pin|title)$/))) return this.lineAction(decodeURIComponent(r[1]), r[2], body, !fullPath.includes('dryRun=false'), new URLSearchParams(qs).get('afterTurn') === 'true', fullPath.includes('force=true'));
    if ((r = m(/^\/v1\/(workspaces|folders|groups)(?:\/([^/]+))?$/))) return this.wsRoute(method, r[1] as WsKind, r[2] && decodeURIComponent(r[2]), body);
    if (method === 'POST' && path === '/v1/broadcast') return this.broadcast(body);
    if (method === 'POST' && (r = m(/^\/v1\/ports\/([^/]+)\/kill$/))) return this.killPortProcess(decodeURIComponent(r[1]), body);
    if (method === 'DELETE' && (r = m(/^\/v1\/terms\/([^/]+)$/))) return this.deleteTerm(decodeURIComponent(r[1]));
    if ((r = m(/^\/v1\/terms\/([^/]+)\/(resize|kill|title)$/))) return this.termAction(decodeURIComponent(r[1]), r[2], body);
    if (method === 'GET' && path === '/v1/power/lid') return { ...this.lidPower };
    if (method === 'PUT' && path === '/v1/power/lid') {
      if (typeof body?.enabled !== 'boolean') throw new DaemonError(400, 'enabled must be a boolean');
      this.lidPower = { ...this.lidPower, enabled: body.enabled, active: body.enabled, error: null };
      return { ...this.lidPower };
    }
    if (method === 'GET' && path === '/v1/tasks/auto-organize') return { enabled: this.autoOrganize };
    if (method === 'PUT' && path === '/v1/tasks/auto-organize') {
      this.autoOrganize = body?.enabled === true;
      return { enabled: this.autoOrganize };
    }
    if (method === 'GET' && path === '/v1/tasks/auto-concurrency') return { value: this.autoConcurrencyValue };
    if (method === 'PUT' && path === '/v1/tasks/auto-concurrency') {
      const v = body?.value;
      if (typeof v !== 'number' || !Number.isInteger(v) || v < 1 || v > 16) throw new DaemonError(400, 'value must be an integer from 1 to 16');
      this.autoConcurrencyValue = v;
      return { value: v };
    }
    if (method === 'GET' && path === '/v1/tasks/agent-tasks') return { enabled: this.agentTasks };
    if (method === 'PUT' && path === '/v1/tasks/agent-tasks') {
      if (typeof body?.enabled !== 'boolean') throw new DaemonError(400, 'enabled must be a boolean');
      this.agentTasks = body.enabled;
      return { enabled: this.agentTasks };
    }
    if (method === 'POST' && path === '/v1/tasks/organize') return this.organize(body);
    if (path.startsWith('/v1/organize/')) return this.organizeRoute(method, path, body);
    if (path === '/v1/proofs/pr-images' && (method === 'GET' || method === 'PUT')) {
      if (method === 'PUT') {
        if (typeof body?.value !== 'boolean') throw new DaemonError(400, 'value must be a boolean');
        this.proofImagesInPr = body.value;
      }
      return { value: this.proofImagesInPr };
    }
    if ((r = m(/^\/v1\/tasks\/([^/]+)\/proofs(?:\/([^/]+))?(?:\/(thumb))?$/))) return this.proofsRoute(method, decodeURIComponent(r[1]), r[2] ? decodeURIComponent(r[2]) : undefined, body, new URLSearchParams(qs), r[3] === 'thumb');
    if ((r = m(/^\/v1\/tasks\/([^/]+)\/messages$/))) return this.messagesRoute(method, decodeURIComponent(r[1]), body);
    if ((r = m(/^\/v1\/tasks\/([^/]+)(?:\/(start|review))?$/))) return this.taskAction(method, decodeURIComponent(r[1]), r[2], body);
    const sc = this.scm.route(method, path, new URLSearchParams(qs), body);
    if (sc !== undefined) return sc;
    const g = this.git.route(method, path, new URLSearchParams(qs), body);
    if (g !== undefined) return g;
    throw new DaemonError(404, `no route ${method} ${path}`);
  }

  private chats = new Map<string, ChatEntry[]>();

  private chatOf(id: string): ChatEntry[] {
    let c = this.chats.get(id);
    if (!c) this.chats.set(id, (c = seedChat()));
    return c;
  }

  private agentChat(id: string, agentId: string, q: URLSearchParams): unknown {
    const l = this.findLine(id);
    const entries = seedAgentChat(agentId);
    if (!entries) throw new DaemonError(404, `no sub-agent ${agentId}`);
    return { ...chatPage(id, l.line.agent, entries, q), agentId };
  }

  private chatRoute(id: string, action: string, q: URLSearchParams, body: any): unknown {
    const l = this.findLine(id);
    if (action === 'chat') {
      if (!['claude', 'codex', 'gemini', 'vibe', 'pi', 'maki'].includes(l.line.agent)) throw new DaemonError(409, `no chat parser for ${l.line.agent}`);
      return chatPage(id, l.line.agent, this.chatOf(id), q);
    }
    if (action === 'screen') return mockScreen(id);
    if (action === 'keys') {
      const keys: string[] = Array.isArray(body?.keys) ? body.keys : [];
      if (l.local?.needsInput) {
        l.local = { ...l.local, needsInput: false, busy: true };
        this.emit('line.updated', { line: l.line, local: l.local });
      }
      return { sent: keys.length + (typeof body?.text === 'string' && body.text ? 1 : 0) };
    }
    return { commands: MOCK_COMMANDS };
  }

  private chatImage(id: string, q: URLSearchParams): ArrayBuffer {
    this.findLine(id);
    const num = (k: string) => (/^\d+$/.test(q.get(k) ?? '') ? Number(q.get(k)) : null);
    const at = num('at');
    const i = num('i');
    if (at === null || i === null) throw new DaemonError(400, 'at and i must be non-negative integers');
    const e = this.chatOf(id).find((x) => x.imagesAt === at);
    if (!e || i >= (e.images ?? 0)) throw new DaemonError(404, `no image ${i} at ${at}`);
    return Uint8Array.from(atob(MOCK_PNG), (ch) => ch.charCodeAt(0)).buffer;
  }

  private chatSent(target: string, text: string) {
    if (!target.startsWith('line:')) return;
    const id = target.slice(5);
    const c = this.chats.get(id);
    if (!c) return;
    const rev = c.reduce((m, e) => Math.max(m, e.rev), 0) + 1;
    c.push({ id: `u${rev}`, seq: c.length + 1, rev, kind: 'user', at: new Date().toISOString(), ...folded(text) });
    this.emit('line.chat', { lineId: id, cursor: rev });
  }

  private findLine(id: string) {
    const l = this.lines.find((x) => x.line.id === id);
    if (!l) throw new DaemonError(404, `no line matches '${id}'`);
    return l;
  }

  vanish(id: string, announce = true) {
    this.lines = this.lines.filter((l) => l.line.id !== id);
    if (announce) this.emit('line.removed', { lineId: id });
  }

  private cancelHold(id: string) {
    const l = this.lines.find((x) => x.line.id === id);
    if (!l) throw new DaemonError(404, `no line matches '${id}'`);
    if (l.local?.holdPending) {
      l.local = { ...l.local, holdPending: undefined };
      this.emit('line.updated', { line: l.line, local: l.local });
    } else if (this.applyingHolds.has(id)) throw new DaemonError(409, 'the hold is already being applied');
    return { lineId: id, holdPending: false };
  }

  /** Hold with afterTurn: queue while the turn runs or the agent waits for the user, like the daemon. */
  private holdAfterTurn(l: LocalLine, dry: boolean): unknown {
    const id = l.line.id;
    const predicates = this.holdChecks(l);
    const failed = Object.entries(predicates).filter(([, p]) => !p.ok).map(([k]) => k);
    // Like the daemon: only turn-bound failures queue; alive and notPinned are refused.
    if (failed.some((k) => !['atPrompt', 'inputEmpty', 'noToolRunning', 'notNeedsInput'].includes(k))) throw new DaemonError(409, 'refused', { lineId: id, action: 'none', predicates, steps: [] });
    if (!failed.length) return dry ? { lineId: id, action: 'would-hold', predicates, steps: [`SIGTERM ${l.local?.pid ?? '?'}`] } : this.holdNow(l);
    if (dry) return { lineId: id, action: 'would-hold-pending', predicates, steps: [`record a pending hold on ${id}`, 'hold it when the turn ends and the agent is not waiting for you'] };
    l.local = { ...l.local, holdPending: true };
    this.emit('line.updated', { line: l.line, local: l.local });
    return { lineId: id, action: 'hold-pending', predicates, steps: [`record a pending hold on ${id}`, 'hold it when the turn ends and the agent is not waiting for you'] };
  }

  private blockedSince = new Map<string, number>();
  private applyingHolds = new Set<string>();

  /** A lasting failed predicate (task, pin) blocks a pending hold; like the daemon it is dropped once blocked for 10 s. */
  private dropBlockedHold(p: LocalLine, failed: { name: string; detail?: string }[]) {
    const id = p.line.id;
    const since = this.blockedSince.get(id) ?? Date.now();
    this.blockedSince.set(id, since);
    if (Date.now() - since < 10_000) return;
    this.blockedSince.delete(id);
    p.local = { ...p.local, holdPending: undefined };
    this.emit('line.hold_refused', { lineId: id, failed, error: null });
    this.emit('line.updated', { line: p.line, local: p.local });
  }

  private holdChecks(l: LocalLine): Record<string, { ok: boolean; detail?: string }> {
    const alive = l.line.state !== 'held' && l.line.state !== 'hung-up';
    const check = (ok: boolean, detail: string) => (ok ? { ok } : { ok, detail });
    const tool = l.local?.subagents ? 'a subagent is running' : l.local?.tasks ? 'a background task is running' : '';
    return {
      alive: check(alive, 'no live agent process for this line'),
      inTmux: { ok: true },
      atPrompt: check(!l.local?.busy, 'agent is mid-turn'),
      inputEmpty: { ok: true },
      noToolRunning: check(!tool, tool),
      notPinned: check(!l.local?.pinned, 'line is pinned'),
      notNeedsInput: check(!l.local?.needsInput, 'agent is waiting for you'),
    };
  }

  private notesRoute(method: string, lineId: string, noteId: string | undefined, body: any): NotesReply {
    if (!((method === 'POST' && !noteId) || ((method === 'PUT' || method === 'DELETE') && noteId))) throw new DaemonError(404, 'not found');
    let text: string | null = null;
    if (method !== 'DELETE') {
      if (typeof body?.text !== 'string') throw new DaemonError(400, 'text (string) required');
      text = cleanNote(body.text);
      if (!text) throw new DaemonError(400, 'note text required');
    }
    const l = this.lines.find((x) => x.line.id === lineId || x.line.agentSessionId === lineId);
    if (!l) throw new DaemonError(404, `no line matches '${lineId}'`);
    const notes = [...(l.local?.notes ?? [])];
    const at = new Date().toISOString().replace(/\.\d+Z$/, 'Z');
    let note: Note | null = null;
    const i = noteId ? notes.findIndex((n) => n.id === noteId) : -1;
    if (noteId && i < 0) throw new DaemonError(404, `no note ${noteId}`);
    if (method === 'POST') {
      if (notes.length >= NOTES_MAX) throw new DaemonError(409, `at most ${NOTES_MAX} notes per session`);
      note = { id: `note-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 8)}`, text: text!, createdAt: at, updatedAt: at };
      notes.push(note);
    } else if (method === 'PUT') {
      note = notes[i].text === text ? notes[i] : { ...notes[i], text: text!, updatedAt: at };
      notes[i] = note;
    } else notes.splice(i, 1);
    l.local = { ...l.local, notes };
    this.emit('line.updated', { line: l.line, local: { notes } });
    return { lineId: l.line.id, note, notes: structuredClone(notes) };
  }

  private holdNow(l: LocalLine) {
    const from = l.line.state;
    l.line.state = 'held';
    l.local = { ...l.local, busy: false, needsInput: false, holdPending: undefined, heldReason: 'user', heldAt: new Date().toISOString() };
    this.emit('line.state_changed', { line: l.line, from, to: 'held', local: l.local });
    return { lineId: l.line.id, action: 'held', predicates: {} };
  }

  private lineAction(id: string, action: string, body: any, dry = false, afterTurn = false, force = false): unknown {
    const l = this.findLine(id);
    if (action === 'hold' && afterTurn) return this.holdAfterTurn(l, dry);
    if (action === 'hold' || action === 'close') {
      // The daemon ignores force on hold; on close it skips the predicates of a live line.
      const alive = l.line.state !== 'held' && l.line.state !== 'hung-up';
      const predicates = action === 'close' && (force || !alive) ? {} : this.holdChecks(l);
      const plan = { lineId: id, action: 'none', predicates, steps: alive ? [`SIGTERM ${l.local?.pid ?? '?'}`] : [] };
      if (Object.values(predicates).some((p) => !p.ok)) throw new DaemonError(409, 'HTTP 409', plan);
      if (action === 'close') plan.steps.push(`mark ${id} hung-up${alive ? '' : ' (no live process)'}`);
      if (dry) return { ...plan, action: action === 'hold' ? 'would-hold' : 'would-close' };
    }
    switch (action) {
      case 'activity':
        if (!this.agents.find((a) => a.id === l.line.agent)?.sessions || !this.activity[id]) {
          return { lineId: id, title: l.local?.title ?? '', goal: '', status: l.line.state, needsInput: !!l.local?.needsInput, busy: !!l.local?.busy, workLog: [], todos: [], editedFiles: [], lastAssistantText: '', transcript: false } satisfies Activity;
        }
        return { ...structuredClone(this.activity[id]), transcript: true };
      case 'diff':
        if (l.line.repo === 'unknown') throw new DaemonError(409, 'fatal: not a git repository (or any of the parent directories): .git');
        return { lineId: id, worktree: l.line.worktreePath ?? '', status: ' M src/term.rs\n M tests/term.rs', stat: ' 2 files changed, 21 insertions(+), 3 deletions(-)', diff: bigDiff() ? bigPatch() : DIFF, truncated: false } satisfies Diff;
      case 'hold':
      case 'close': {
        if (action === 'hold') return this.holdNow(l);
        const from = l.line.state;
        l.line.state = 'hung-up';
        l.local = { ...l.local, busy: false, needsInput: false, holdPending: undefined, heldReason: undefined, heldAt: undefined };
        this.emit('line.hung_up', { line: l.line, from, to: l.line.state, local: l.local });
        return { lineId: id, action: 'closed', predicates: {} };
      }
      case 'pin':
        l.local = { ...l.local, pinned: !!body?.pinned };
        this.emit('line.updated', { line: l.line, local: l.local });
        return {};
      case 'title': {
        if (!body || !('title' in body) || (body.title !== null && typeof body.title !== 'string')) throw new DaemonError(400, 'title (string or null) required');
        const titleOverride = body.title === null ? null : cleanTitle(body.title);
        l.local = { ...l.local, titleOverride };
        this.emit('line.updated', { line: l.line, local: { titleOverride } });
        return { lineId: id, titleOverride };
      }
      case 'resume': {
        const existing = this.terms.find((t) => t.lineId === id && !t.exited);
        if (existing) {
          if (l.line.state === 'held') {
            l.line.state = 'active';
            l.local = { ...l.local, heldReason: undefined, heldAt: undefined };
            this.emit('line.state_changed', { line: l.line, from: 'held', to: 'active', local: l.local });
          }
          return existing;
        }
        if (body?.attachOnly) throw new DaemonError(409, 'the agent is not running: resume it to start it again');
        const from = l.line.state;
        l.line.state = 'active';
        l.local = { ...l.local, heldReason: undefined, heldAt: undefined };
        this.emit('line.state_changed', { line: l.line, from, to: 'active', local: l.local });
        return this.spawn({ cwd: l.line.worktreePath ?? ROOT, cmd: [l.line.agent, '--resume', id], cols: 120, rows: 32, title: l.local?.title ?? undefined, lineId: id }, l.line.agent);
      }
    }
    return {};
  }

  private wsRoute(method: string, kind: WsKind, id: string | undefined, body: any): unknown {
    const list = this[kind] as (Workspace | Folder | Group)[];
    const single = kind.slice(0, -1) as 'workspace' | 'folder' | 'group';
    const now = new Date().toISOString();
    if (method === 'GET' && !id) return structuredClone(list).sort((a, b) => Number((b as Workspace).pinned ?? 0) - Number((a as Workspace).pinned ?? 0) || a.rank - b.rank);
    if (method === 'POST' && !id) {
      const name = String(body?.name ?? '').trim();
      let item: Workspace | Folder | Group;
      if (kind === 'workspaces' && body?.kind === 'subject') {
        if (body.path != null) throw new DaemonError(400, 'a subject has no path, give cwd');
        if (!name) throw new DaemonError(400, 'name required');
        const parent = this.wsParent(body);
        const cwd = body?.cwd == null && parent ? parent.path! : this.subjectCwd(body.cwd);
        item = { id: `ws_${Math.random().toString(36).slice(2, 8)}`, name, path: null, kind: 'subject', cwd, parentId: parent?.id ?? null, station: 'atlas', folderId: body?.folderId ?? null, pinned: !!body?.pinned, archived: false, auto: false, rank: Date.now(), tabs: [], notifyIdle: false, createdAt: now, updatedAt: now } as unknown as Workspace;
      } else if (kind === 'workspaces') {
        if (body?.kind != null && body.kind !== 'dir') throw new DaemonError(400, 'kind must be "dir" or "subject"');
        const path = String(body?.path ?? '').trim().replace(/^~(?=\/|$)/, HOME).replace(/\/+$/, '');
        if (!path) throw new DaemonError(400, 'path required');
        if (!path.startsWith('/')) throw new DaemonError(400, 'path must be absolute');
        const parent = this.wsParent(body);
        if (!parent && body?.cwd != null) throw new DaemonError(400, 'cwd is only for subjects and nested workspaces');
        if (parent && (path === parent.path || !path.startsWith(`${parent.path}/`))) throw new DaemonError(400, `${path} is not inside ${parent.path}`);
        const cwd = body?.cwd == null ? null : this.subjectCwd(body.cwd);
        const existing = this.workspaces.find((w) => w.path === path);
        if (existing) {
          if (parent && !existing.parentId && !this.workspaces.some((w) => w.parentId === existing.id)) {
            Object.assign(existing, { parentId: parent.id, folderId: null, pinned: false, cwd, archived: false, updatedAt: now }, body?.name != null ? { name } : {});
            this.emit('workspace.updated', { workspace: existing });
          }
          return structuredClone(existing);
        }
        item = { id: `ws_${Math.random().toString(36).slice(2, 8)}`, name: name || path.split('/').pop() || path, path, station: 'atlas', kind: 'dir', cwd, parentId: parent?.id ?? null, folderId: body?.folderId ?? null, pinned: !!body?.pinned, archived: false, auto: false, rank: Date.now(), tabs: [], notifyIdle: false, createdAt: now, updatedAt: now } as unknown as Workspace;
      } else {
        if (!name) throw new DaemonError(400, 'name required');
        if (kind === 'folders') {
          const parent = body?.parentId ? this.folders.find((f) => f.id === body.parentId) : null;
          if (body?.parentId && (!parent || parent.parentId)) throw new DaemonError(400, 'parentId must be a top-level folder');
          item = { id: `f_${Math.random().toString(36).slice(2, 8)}`, name, parentId: parent?.id ?? null, rank: body?.rank ?? Date.now(), collapsed: false, createdAt: now, updatedAt: now };
        } else item = { id: `g_${Math.random().toString(36).slice(2, 8)}`, name, rank: Date.now(), members: body?.members ?? [], notifyIdle: false, createdAt: now, updatedAt: now };
      }
      list.push(item);
      this.emit(`${single}.created` as EventType, { [single]: item });
      return structuredClone(item);
    }
    const item = list.find((x) => x.id === id);
    if (!item) throw new DaemonError(404, `no ${single} ${id}`);
    if (method === 'DELETE') {
      const children = kind === 'workspaces' ? this.workspaces.filter((w) => w.parentId === id).map((w) => w.id) : [];
      const gone = new Set<string>([...children, item.id]);
      (this as any)[kind] = list.filter((x) => !gone.has(x.id));
      if (kind === 'folders') for (const w of this.workspaces) if (w.folderId === id) w.folderId = (item as Folder).parentId;
      for (const g of gone) {
        if (kind === 'workspaces') this.unassign(g);
        this.emit(`${single}.deleted` as EventType, { id: g });
      }
      return children.length ? { deleted: id, children } : { deleted: id };
    }
    if (method === 'PATCH') {
      const { add, remove, id: _i, ...patch } = body ?? {};
      const nested = kind === 'workspaces' && !!(item as Workspace).parentId;
      if (nested && ((patch.folderId != null) || (patch.pinned != null && patch.pinned !== false))) throw new DaemonError(400, 'a nested workspace has no folder and cannot be pinned');
      if (kind === 'workspaces' && 'worktrees' in patch && patch.worktrees !== null && typeof patch.worktrees !== 'boolean') throw new DaemonError(400, 'worktrees must be a boolean');
      if (kind === 'workspaces' && 'cwd' in patch) {
        if ((item as any).kind === 'subject') patch.cwd = this.subjectCwd(patch.cwd);
        else if (nested) patch.cwd = patch.cwd == null ? null : this.subjectCwd(patch.cwd);
        else throw new DaemonError(400, 'cwd is only for subjects and nested workspaces');
      }
      Object.assign(item, patch, { updatedAt: now });
      if (kind === 'groups') {
        const g = item as Group;
        g.members = [...new Set([...g.members.filter((k) => !(remove ?? []).includes(k)), ...(add ?? [])])];
      }
      this.emit(`${single}.updated` as EventType, { [single]: item });
      return structuredClone(item);
    }
    return structuredClone(item);
  }

  private wsParent(body: any): Workspace | null {
    const pid = body?.parentId;
    if (pid == null) return null;
    if (typeof pid !== 'string') throw new DaemonError(400, 'parentId must be a string or null');
    const p = this.workspaces.find((w) => w.id === pid);
    if (!p) throw new DaemonError(400, `no workspace ${pid}`);
    if (p.kind === 'subject' || p.parentId) throw new DaemonError(400, 'the parent must be a top-level folder workspace');
    if (body?.folderId != null || body?.pinned != null) throw new DaemonError(400, 'a nested workspace has no folder and cannot be pinned');
    return p;
  }

  private subjectCwd(raw: unknown): string {
    const cwd = String(raw ?? '').trim().replace(/^~(?=\/|$)/, HOME).replace(/\/+$/, '');
    if (!cwd) throw new DaemonError(400, 'cwd required');
    if (!cwd.startsWith('/')) throw new DaemonError(400, 'cwd must be absolute');
    return cwd;
  }

  private targetsOf(b: BroadcastRequest): string[] {
    if (b.workspaceId) {
      const w = this.workspaces.find((x) => x.id === b.workspaceId);
      if (!w) throw new DaemonError(404, `no workspace ${b.workspaceId}`);
      const repo = MOCK_PROJECTS.find((p) => p.path === w.path)?.repo;
      return this.lines.filter((l) => l.line.repo === repo && l.line.state !== 'held' && l.line.state !== 'hung-up').map((l) => `line:${l.line.id}`);
    }
    if (b.groupId) {
      const g = this.groups.find((x) => x.id === b.groupId);
      if (!g) throw new DaemonError(404, `no group ${b.groupId}`);
      return g.members;
    }
    return [...(b.lineIds ?? []).map((id) => `line:${id}`), ...(b.termIds ?? []).map((id) => `term:${id}`)];
  }

  private busyReason(target: string): string | null {
    const id = target.slice(5);
    if (target.startsWith('term:')) {
      const t = this.terms.find((x) => x.id === id);
      return !t || t.exited ? 'gone' : null;
    }
    const l = this.lines.find((x) => x.line.id === id);
    if (!l || l.line.state === 'held' || l.line.state === 'hung-up') return 'gone';
    if (l.local?.needsInput) return 'needs input';
    if (l.local?.busy) return 'busy';
    return null;
  }

  private broadcast(b: BroadcastRequest): BroadcastResponse {
    const text = String(b?.text ?? '').trim();
    if (!text) throw new DaemonError(400, 'text required');
    const id = `bc_${Math.random().toString(36).slice(2, 8)}`;
    const onlyIdle = b.onlyIdle ?? true;
    const results: BroadcastResult[] = this.targetsOf(b).map((target) => {
      const why = this.busyReason(target);
      if (why === 'gone') return { target, result: 'refused', reason: 'not running' };
      if (!onlyIdle && why === 'needs input' && !b.queue) return { target, result: 'skipped', reason: ASKING };
      if (!why || (!onlyIdle && why === 'busy')) {
        this.delivered.push({ target, text });
        this.chatSent(target, text);
        return { target, result: 'sent' };
      }
      if (b.queue) {
        this.queued.push({ id, target, text, at: Date.now() });
        return { target, result: 'queued', reason: why };
      }
      return { target, result: 'skipped', reason: why };
    });
    return { id, results };
  }

  drainQueue() {
    this.deliverHeld();
    const keep: typeof this.queued = [];
    for (const q of this.queued) {
      const why = this.busyReason(q.target);
      if (why === 'gone') this.emit('broadcast.delivered', { id: q.id, target: q.target, result: 'dropped', reason: 'not running' });
      else if (why) keep.push(q);
      else {
        this.delivered.push({ target: q.target, text: q.text });
        this.chatSent(q.target, q.text);
        this.emit('broadcast.delivered', { id: q.id, target: q.target, result: 'sent' });
      }
    }
    this.queued = keep;
  }

  private assignWorkspace(kind: string, id: string, body: any): unknown {
    const wid = body?.workspaceId;
    if (wid !== null && typeof wid !== 'string') throw new DaemonError(400, 'workspaceId must be a string or null');
    if (kind === 'lines') {
      const l = this.findLine(id);
      if (wid !== null && !this.workspaces.some((w) => w.id === wid)) throw new DaemonError(404, `no workspace ${wid}`);
      l.local = { ...l.local, workspaceId: wid };
      this.emit('line.updated', { line: l.line, local: l.local });
      // Like the daemon: clearing a line also clears its term, or the scan would re-inherit it.
      if (wid === null) {
        for (const t of this.terms.filter((x) => x.lineId === l.line.id && x.workspaceId)) {
          delete t.workspaceId;
          this.emit('term.updated', { term: { ...t, workspaceId: null } });
        }
      }
      return { lineId: id, workspaceId: wid };
    }
    const t = this.terms.find((x) => x.id === id);
    if (!t) throw new DaemonError(404, DAEMON_ERRORS.noTerm.text(id));
    if (wid !== null && !this.workspaces.some((w) => w.id === wid)) throw new DaemonError(404, `no workspace ${wid}`);
    if (wid) t.workspaceId = wid;
    else delete t.workspaceId;
    this.emit('term.updated', { term: t });
    return structuredClone(t);
  }

  private unassign(workspaceId: string) {
    for (const l of this.lines.filter((x) => x.local?.workspaceId === workspaceId)) {
      l.local = { ...l.local, workspaceId: null };
      this.emit('line.updated', { line: l.line, local: l.local });
    }
    for (const t of this.terms.filter((x) => x.workspaceId === workspaceId)) {
      delete t.workspaceId;
      this.emit('term.updated', { term: { ...t, workspaceId: null } });
    }
  }

  private deleteTerm(id: string): unknown {
    const t = this.terms.find((x) => x.id === id);
    if (!t) throw new DaemonError(404, DAEMON_ERRORS.noTerm.text(id));
    if (!t.exited) throw new DaemonError(409, DAEMON_ERRORS.termStillRunning.text);
    this.terms = this.terms.filter((x) => x.id !== id);
    return { deleted: id };
  }

  private termAction(id: string, action: string, body: any): unknown {
    const t = this.terms.find((x) => x.id === id);
    if (!t) throw new DaemonError(404, DAEMON_ERRORS.noTerm.text(id));
    if (action === 'resize') {
      const given = [body?.cols, body?.rows];
      if (given.every((v) => v == null)) throw new DaemonError(400, DAEMON_ERRORS.termSizeRequired.text);
      if (!given.every((v) => Number.isInteger(v) && v >= 1 && v <= 1000)) throw new DaemonError(400, DAEMON_ERRORS.termSize.text);
      if (t.exited) throw new DaemonError(409, DAEMON_ERRORS.termExited.text);
      Object.assign(t, { cols: body.cols, rows: body.rows });
      this.emit('term.updated', { term: t });
    }
    if (action === 'title') {
      if (!body || !('title' in body) || (body.title !== null && typeof body.title !== 'string')) throw new DaemonError(400, 'title (string or null) required');
      t.titleOverride = body.title === null ? null : cleanTitle(body.title);
      this.emit('term.updated', { term: t });
    }
    if (action === 'kill') {
      if (body?.confirm !== true) throw new DaemonError(400, DAEMON_ERRORS.killNeedsConfirm.text);
      if (t.exited) throw new DaemonError(409, DAEMON_ERRORS.termExited.text);
      t.exited = true;
      t.exitCode = 1;
      this.emit('term.exited', { term: t });
    }
    return structuredClone(t);
  }

  private createTerm(body: NewTerm & { workspaceId?: unknown }): Term {
    const wid = body?.workspaceId;
    if (wid == null) return this.startTerm(body);
    if (typeof wid !== 'string') throw new DaemonError(400, 'workspaceId must be a string');
    const w = this.workspaces.find((x) => x.id === wid) as (Workspace & { kind?: string; cwd?: string | null }) | undefined;
    if (!w) throw new DaemonError(404, `no workspace ${wid}`);
    const { workspaceId: _w, ...rest } = body;
    const term = this.startTerm({ ...rest, cwd: rest.cwd ?? (w.kind === 'subject' ? w.cwd! : w.path!) });
    const stored = this.terms.find((x) => x.id === term.id);
    if (stored) stored.workspaceId = w.id;
    term.workspaceId = w.id;
    // Like the scan, but only at creation with a given lineId (the daemon also inherits on later scans).
    const line = this.lines.find((x) => x.line.id === term.lineId);
    if (line && !line.local?.workspaceId) {
      line.local = { ...line.local, workspaceId: w.id };
      this.emit('line.updated', { line: line.line, local: line.local });
    }
    return term;
  }

  private installed = new Set<string>();

  private rescanAgents(): AgentInfo[] {
    for (const a of this.agents) if (this.installed.has(a.id)) Object.assign(a, { installed: true, version: '0.0.0' });
    return structuredClone(this.agents);
  }

  private startTerm(body: NewTerm): Term {
    if (body?.install !== undefined) return this.installTerm(body);
    const scopeCwd = body?.cwd;
    const project = body?.worktree && this.projects.find((p) => p.path === body.cwd);
    if (project) {
      const opts = typeof body.worktree === 'object' ? body.worktree : {};
      body = { ...body, cwd: this.git.createIn(project.path, { ...opts, agent: body.agent ?? 'shell' }).path };
    }
    if (body?.agent === undefined) return this.spawn(body, 'shell');
    if (body.cmd) throw new DaemonError(400, 'agent and cmd are mutually exclusive');
    const a = this.agents.find((x) => x.id === body.agent);
    if (!a) throw new DaemonError(400, `unknown agent ${body.agent}`);
    if (!a.installed) throw new DaemonError(400, `${a.name} is not installed`);
    if (body.profile && body.profile !== 'none' && !this.profileStore.profiles.some((p) => p.id === body.profile)) throw new DaemonError(400, `unknown profile ${body.profile}`);
    const p = isShellId(a.id) ? undefined : resolveProfile(this.profileStore, { explicit: body.profile, cwd: scopeCwd });
    const c = p?.agents[a.id] ?? {};
    const model = body.model || c.model || '';
    const effort = body.effort || c.effort;
    const cmd = isShellId(a.id) ? ['zsh'] : [a.id, ...(this.autoApprove[a.id] ? AUTO_APPROVE_ARGS[a.id] ?? [] : []), ...(model ? ['--model', model] : []), ...(effort && a.efforts.includes(effort) ? ['--effort', effort] : [])];
    const profile = p || model || effort ? { ...(p ? { id: p.id, name: p.name } : {}), ...(model ? { model } : {}), ...(effort ? { effort } : {}) } : undefined;
    return this.spawn({ ...body, cmd, title: body.title ?? (isShellId(a.id) ? 'zsh' : a.name) }, a.id, profile);
  }

  private installTerm(body: NewTerm): Term {
    if (typeof body.install !== 'string') throw new DaemonError(400, 'install must be a string');
    if (body.cmd || body.agent !== undefined) throw new DaemonError(400, 'give either install, agent or cmd');
    const a = this.agents.find((x) => x.id === body.install);
    if (!a) throw new DaemonError(400, `unknown agent ${body.install}`);
    if (!a.installable || !a.install) throw new DaemonError(400, `${a.name} has no install command`);
    this.installed.add(a.id);
    const { install: _i, ...rest } = body;
    const term = this.spawn({ ...rest, cmd: [a.install], title: body.title ?? `Install ${a.name}` }, 'shell');
    if (this.live) this.installTimers.push(setTimeout(() => this.finishInstall(term.id), 1500));
    return term;
  }

  private installTimers: ReturnType<typeof setTimeout>[] = [];

  private finishInstall(id: string) {
    const t = this.terms.find((x) => x.id === id);
    if (!t || t.exited) return;
    Object.assign(t, { exited: true, exitCode: 0 });
    this.emit('term.exited', { term: structuredClone(t) });
  }

  private discover(): { added: number; projects: Project[] } {
    const fresh = DISCOVERABLE.filter((p) => !this.projects.some((x) => x.path === p.path));
    const now = new Date().toISOString();
    for (const p of fresh) {
      this.projects.push(structuredClone(p));
      if (this.workspaces.some((w) => w.path === p.path)) continue;
      const w: Workspace = { id: `ws_${p.name}`, name: p.name, path: p.path, station: 'atlas', folderId: null, pinned: false, archived: false, auto: true, rank: Date.now(), tabs: [], notifyIdle: false, createdAt: now, updatedAt: now };
      this.workspaces.push(w);
      this.emit('workspace.created', { workspace: w });
    }
    return { added: fresh.length, projects: structuredClone(this.projects) };
  }

  private lifecycle: Lifecycle = {
    afterReboot: 'agents',
    autostart: { platform: 'systemd', supported: true, installed: false, enabled: false, current: false, supervised: false, path: null, linger: false, lingerCommand: 'loginctl enable-linger alice' },
  };

  private uninstallRoute(body: { dryRun?: unknown } | undefined): UninstallReport {
    return {
      dryRun: body?.dryRun !== false,
      removed: [
        { kind: 'service', path: `${HOME}/.config/systemd/user/overseer-daemon.service` },
        { kind: 'hook', path: `${HOME}/.claude/settings.json` },
        { kind: 'statusline', path: `${HOME}/.claude/settings.json` },
        { kind: 'backup', path: `${HOME}/.claude/settings.json.bak-202611081200` },
        { kind: 'dir', path: `${HOME}/.overseer` },
        { kind: 'stateDir', path: `${HOME}/.local/state/overseer` },
      ],
      kept: [{ kind: 'worktree', path: `${HOME}/.overseer/worktrees/api/fix-login`, reason: 'uncommitted changes' }],
      errors: [],
    };
  }

  private lifecycleRoute(method: string, body: LifecyclePatch | undefined): Lifecycle {
    if (method === 'PATCH' && body) {
      if (body.afterReboot) {
        if (!['agents', 'shells', 'nothing'].includes(body.afterReboot)) throw new DaemonError(400, 'afterReboot must be agents, shells or nothing');
        this.lifecycle.afterReboot = body.afterReboot;
      }
      if (body.autostart !== undefined) {
        const on = body.autostart;
        this.lifecycle.autostart = { ...this.lifecycle.autostart, installed: on, enabled: on, current: on, path: on ? `${HOME}/.config/systemd/user/overseer-daemon.service` : null };
      }
      if (body.linger) this.lifecycle.autostart = { ...this.lifecycle.autostart, linger: true };
    }
    return structuredClone(this.lifecycle);
  }

  private uploaded = new Set<string>();

  private storeUpload(raw: string, size: number): UploadResult {
    const name = raw.split(/[\\/]/).pop()?.replace(/[^\w.-]/g, '_').replace(/^\.+/, '') || 'upload';
    const ext = /\.([A-Za-z0-9]{1,10})$/.exec(name)?.[1]?.toLowerCase();
    const file = `${Math.random().toString(36).slice(2, 8).padEnd(6, '0')}${ext ? `.${ext}` : ''}`;
    this.uploaded.add(`${HOME}/.overseer/u/${file}`);
    this.sizes.set(`${HOME}/.overseer/u/${file}`, size);
    return { path: `${HOME}/.overseer/u/${file}`, short: `~/.overseer/u/${file}`, name, size };
  }

  private sizes = new Map<string, number>();

  private feedbackAttachments(list: unknown) {
    if (list == null) return;
    if (!Array.isArray(list)) throw new DaemonError(400, 'attachments must be a list');
    if (list.length > 20) throw new DaemonError(400, 'at most 20 attachments');
    for (const it of list) {
      const raw = it?.path;
      if (typeof raw !== 'string') throw new DaemonError(400, 'attachment path required');
      if (!this.uploaded.has(raw)) throw new DaemonError(400, raw.startsWith(`${HOME}/.overseer/u/`) ? `${raw}: no such upload` : `${raw} is not an upload`);
      const name = typeof it.name === 'string' && it.name.trim() ? it.name.trim() : raw.slice(raw.lastIndexOf('/') + 1);
      const p = attachProblem(name, this.sizes.get(raw) ?? 0);
      if (p === 'type') throw new DaemonError(400, `${name}: GitHub only accepts ${IMAGE_EXTS.join(', ')} and ${VIDEO_EXTS.join(', ')} attachments`);
      if (p) throw new DaemonError(400, `${name} is larger than ${p === 'image' ? 10 : 100} MB`);
    }
  }

  private keepAttachments(id: string, list: unknown): string[] {
    if (list == null) return [];
    if (!Array.isArray(list)) throw new DaemonError(400, 'attachments must be a list');
    if (list.length > 20) throw new DaemonError(400, 'at most 20 attachments');
    const files = list.map((it) => {
      const raw = it?.path;
      if (typeof raw !== 'string') throw new DaemonError(400, 'attachment path required');
      const dir = `${HOME}/.overseer/u/`;
      if (!this.uploaded.has(raw)) throw new DaemonError(400, raw.startsWith(dir) ? `${raw}: no such upload` : `${raw} is not an upload`);
      const n = typeof it.name === 'string' ? it.name.trim() : '';
      const plain = n && !/[/\\\0]/.test(n) && n !== '.' && n !== '..';
      return { raw, name: plain ? n.replace(/[^A-Za-z0-9._-]/g, '_').replace(/_+/g, '_').replace(/^\.+/, '').slice(0, 80) || 'file' : raw.slice(dir.length) };
    });
    const kept: string[] = [];
    files.forEach(({ raw, name }, i) => {
      const to = `${HOME}/.overseer/tasks/${id}/${name}`;
      kept.push(kept.includes(to) ? `${HOME}/.overseer/tasks/${id}/${i + 1}-${name}` : to);
      this.uploaded.delete(raw);
    });
    return kept;
  }

  async uploadFile(path: string, onProgress?: (p: UploadProgress) => void): Promise<UploadResult> {
    if (path.endsWith('/')) throw new DaemonError(400, `${path}: folders can't be uploaded`);
    const total = 3 * 1024 * 1024;
    for (let i = 0; i <= 4; i++) {
      onProgress?.({ sent: (total * i) / 4, total });
      if (i < 4 && this.delayMs) await new Promise((r) => setTimeout(r, this.delayMs / 2));
    }
    return this.storeUpload(path, total);
  }

  async fetchBytes(path: string): Promise<ArrayBuffer> {
    const u = new URL(path, 'http://mock');
    const img = /^\/v1\/lines\/([^/]+)\/chat\/image$/.exec(u.pathname);
    if (img) return this.chatImage(decodeURIComponent(img[1]), u.searchParams);
    const file = u.searchParams.get('path') ?? '';
    if (u.pathname !== '/v1/file' || !file) throw new DaemonError(400, 'path required');
    if (!/^[~/]/.test(file) && !u.searchParams.get('term') && !u.searchParams.get('line')) throw new DaemonError(400, 'relative path needs a known term');
    if (this.delayMs) await new Promise((r) => setTimeout(r, this.delayMs));
    const kind = fileKind(file);
    if (kind === 'image' && file.toLowerCase().endsWith('.svg')) return utf8(mockSvg(file));
    if (kind === 'image') return Uint8Array.from(atob(MOCK_PNG), (ch) => ch.charCodeAt(0)).buffer;
    if (kind === 'markdown') return utf8(`# ${file.slice(file.lastIndexOf('/') + 1)}\n\nA **demo** file rendered in the app.\n\n- Images, video and audio\n- PDF and \`markdown\`\n\n\`\`\`ts\nconst ok = true;\n\`\`\`\n`);
    if (kind === 'text') return utf8(Array.from({ length: 40 }, (_, i) => `${String(i + 1).padStart(3)}  demo line for ${file}`).join('\n'));
    throw new DaemonError(404, 'not in demo');
  }

  async savePaste(name: string, bytes: Uint8Array): Promise<string> {
    return `/tmp/overseer-paste/${Date.now()}-${this.storeUpload(name, bytes.length).name}`;
  }

  async saveDownload(name: string, bytes: Uint8Array): Promise<string> {
    const url = URL.createObjectURL(new Blob([bytes as BlobPart]));
    const a = Object.assign(document.createElement('a'), { href: url, download: name });
    a.click();
    setTimeout(() => URL.revokeObjectURL(url), 0);
    return name;
  }

  private sourcesOf(project: string): TaskSource[] {
    if (!project.startsWith('/')) throw new DaemonError(400, 'project must be an absolute path');
    const repo = this.projects.find((p) => p.path === project)?.repo ?? '';
    const own = this.taskSources.filter((s) => s.project === project).map(({ project: _, ...s }) => s);
    const [, host, path] = /^([^/]+)\/(.+)$/.exec(repo) ?? [];
    const kind = host === 'github.com' ? 'github' : host?.includes('gitlab') ? 'gitlab' : null;
    const target = kind === 'gitlab' && host !== 'gitlab.com' ? `https://${repo}` : path;
    const implicit: TaskSource[] = kind && !own.some((s) => s.kind === kind && s.target === target) ? [{ id: kind, kind, target, implicit: true }] : [];
    return [...implicit, ...own];
  }

  private addSource(body: { project?: string; kind?: string; target?: string }): TaskSource {
    const project = String(body?.project ?? '');
    const target = String(body?.target ?? '').trim();
    if (!project.startsWith('/')) throw new DaemonError(400, 'project must be an absolute path');
    if (body?.kind === 'github' && !/^[A-Za-z0-9][\w.-]*\/[A-Za-z0-9][\w.-]*$/.test(target)) throw new DaemonError(400, 'GitHub source must look like owner/repo');
    if (body?.kind === 'gitlab' && !/^(https:\/\/[\w.-]+\/)?[A-Za-z0-9][\w.-]*(\/[A-Za-z0-9][\w.-]*)+$/.test(target)) throw new DaemonError(400, 'GitLab source must look like group/repo or https://host/group/repo');
    if (body?.kind === 'jira' && !target) throw new DaemonError(400, 'Jira source needs a JQL query');
    if (body?.kind !== 'github' && body?.kind !== 'gitlab' && body?.kind !== 'jira') throw new DaemonError(400, 'kind must be one of github, gitlab, jira');
    if (this.taskSources.some((s) => s.project === project && s.kind === body.kind && s.target === target)) throw new DaemonError(409, 'this source is already added');
    const src: TaskSource = { id: `src_${Math.random().toString(36).slice(2, 8)}`, kind: body.kind, target, implicit: false };
    this.taskSources.push({ ...src, project });
    return structuredClone(src);
  }

  private removeSource(id: string) {
    const i = this.taskSources.findIndex((s) => s.id === id);
    if (i < 0) throw new DaemonError(404, `no source ${id}`);
    this.taskSources.splice(i, 1);
    return { ok: true };
  }

  private sourceItems(project: string): SourceItems {
    const sources = this.sourcesOf(project);
    const items: SourceItem[] = [];
    const errors: SourceItems['errors'] = [];
    for (const s of sources) {
      if (s.target.includes('fail')) {
        errors.push({ source: s.id, error: `${{ github: 'gh', gitlab: 'glab', jira: 'jira' }[s.kind]} issue: could not resolve ${s.target}` });
        continue;
      }
      if (s.kind === 'github') {
        for (const [n, title] of [
          [66, 'Idea: Run command with ! like claude code'],
          [63, "Bug: Doesn't reduce text correctly"],
          [50, 'Idea: add an option to add tasks to a project from multi sources'],
        ] as const) {
          items.push({ source: s.id, kind: 'github', key: `#${n}`, title, body: `Reported from Overseer.\n\nSee ${s.target}#${n}.`, url: `https://github.com/${s.target}/issues/${n}`, taskType: title.startsWith('Bug') ? 'fix' : 'feature' });
        }
      } else if (s.kind === 'gitlab') {
        items.push({ source: s.id, kind: 'gitlab', key: '#12', title: 'Pipeline cache misses on main', body: 'Cache key changes every run.', url: `https://gitlab.com/${s.target}/-/issues/12`, taskType: 'fix' });
      } else {
        items.push({ source: s.id, kind: 'jira', key: 'PROJ-1204', title: 'Export orders as CSV', body: '', url: '', ticketKey: 'PROJ-1204', taskType: 'feature' });
        items.push({ source: s.id, kind: 'jira', key: 'OPS-7', title: 'Rotate staging certificates', body: '', url: '', ticketKey: null, taskType: null });
      }
    }
    return { sources, items, errors };
  }

  private createProject(body: { path?: string }): Project {
    const raw = String(body?.path ?? '').trim().replace(/^~(?=\/|$)/, '/home/alice').replace(/\/+$/, '');
    if (!raw.startsWith('/')) throw new DaemonError(400, `${body?.path ?? ''}: not a directory`);
    const known = this.projects.find((p) => raw === p.path || raw.startsWith(`${p.path}/`));
    if (known) return structuredClone(known);
    if (/not-a-repo|tmp/.test(raw)) throw new DaemonError(400, `${raw}: not a git repository`);
    const p: Project = { path: raw, name: raw.split('/').pop() || raw, repo: 'unknown' };
    this.projects.push(p);
    return structuredClone(p);
  }

  private spawn(body: NewTerm, agent: string, profile?: ProfileChip): Term {
    const t: Term = {
      id: `tm_${Math.random().toString(36).slice(2, 8)}`,
      pid: 6000 + this.terms.length,
      cwd: body.cwd ?? '/home/alice',
      cmd: body.cmd?.length ? body.cmd : ['zsh'],
      title: body.title ?? body.cmd?.[0] ?? 'zsh',
      agent,
      cols: body.cols ?? 80,
      rows: body.rows ?? 24,
      createdAt: new Date().toISOString(),
      exited: false,
      lineId: body.lineId ?? null,
      taskId: body.taskId ?? null,
      ...(profile ? { profile } : {}),
    };
    this.terms.push(t);
    this.emit('term.created', { term: t });
    return structuredClone(t);
  }

  private saveProfiles(body: Partial<ProfilesStore>): ProfilesStore {
    const next = structuredClone(this.profileStore);
    if (body?.default !== undefined) next.default = body.default;
    if (body?.scopes) next.scopes = body.scopes;
    if (body?.types) next.types = body.types;
    if (body?.profiles) next.profiles = [...next.profiles.filter((p) => p.builtin), ...body.profiles.filter((p: Profile) => !p.builtin)];
    const ids = next.profiles.map((p) => p.id);
    if (next.default && next.default !== 'none' && !ids.includes(next.default)) throw new DaemonError(400, `unknown default profile ${next.default}`);
    for (const [ty, id] of Object.entries(next.types ?? {})) {
      if (!TASK_TYPES.includes(ty as TaskType)) throw new DaemonError(400, `unknown task type ${JSON.stringify(ty)}, expected one of ${TASK_TYPES.join(', ')}`);
      if (!id || (id !== 'none' && !ids.includes(id))) throw new DaemonError(400, `task type ${ty}: unknown profile ${id}`);
    }
    this.profileStore = next;
    this.emit('profiles.changed', {});
    return structuredClone(next);
  }

  private applyFiles(body: { profile: string; dryRun?: boolean; files?: string[] }) {
    const p = this.profileStore.profiles.find((x) => x.id === body?.profile);
    if (!p) throw new DaemonError(400, `unknown profile ${body?.profile}`);
    const files = Object.entries(p.agents).sort(([a], [b]) => a.localeCompare(b)).flatMap(([agent, c]) => {
      const subs = c.subagents ?? {};
      return MOCK_SUBAGENTS.filter((d) => d.agent === agent).flatMap((d) => {
        const sub = subs[d.name];
        if (!sub) return [];
        const keys = d.agent === 'claude' ? ['model', 'effort'] as const : ['model'] as const;
        const changes = keys.filter((k) => sub[k] && sub[k] !== d[k]).map((k) => ({ key: k, from: d[k], to: sub[k]! }));
        return changes.length ? [{ path: d.path, name: d.name, scope: d.scope, changes }] : [];
      });
    });
    if (body.dryRun !== false) return { dryRun: true, files };
    if (!Array.isArray(body.files)) throw new DaemonError(400, 'files must list the confirmed paths');
    return { dryRun: false, files: files.filter((f) => body.files!.includes(f.path)).map((f) => ({ ...f, written: true, backup: `${f.path}.bak-202610291200` })) };
  }

  private quorumOf(q: unknown): Quorum | null {
    if (q === null) return null;
    if (typeof q !== 'object' || Array.isArray(q)) throw new DaemonError(400, 'quorum must be an object or null');
    const { workers, reviewers } = q as Record<string, unknown>;
    const strings = (v: unknown): v is string[] => Array.isArray(v) && v.every((x) => typeof x === 'string');
    if (!strings(workers) || !workers.length) throw new DaemonError(400, 'quorum.workers must be a non-empty array of agent ids');
    if (!strings(reviewers) || reviewers.length < 1 || reviewers.length > 2) throw new DaemonError(400, 'quorum.reviewers must list 1 or 2 agent ids');
    for (const id of [...workers, ...reviewers]) {
      if (!this.agents.some((a) => a.id === id)) throw new DaemonError(400, `unknown agent ${id}`);
      if (isShellId(id)) throw new DaemonError(400, 'shell cannot join a quorum');
    }
    for (const [name, list] of [['workers', workers], ['reviewers', reviewers]] as const) {
      const dup = list.find((id, i) => list.indexOf(id) !== i);
      if (dup) throw new DaemonError(400, `quorum.${name} lists ${dup} twice`);
    }
    return { workers: [...workers], reviewers: [...reviewers] };
  }

  // mirrors the daemon's agent_of: only the CLIs Overseer supports may run a task
  private agentOf(v: unknown): string | undefined {
    if (v == null) return undefined;
    const ids = MOCK_AGENTS.filter((a) => !isShellId(a.id)).map((a) => a.id);
    if (typeof v === 'string' && ids.includes(v)) return v;
    throw new DaemonError(400, `agent must be one of ${ids.join(', ')}`);
  }

  private createTask(body: NewTask): Task {
    if (!body?.title?.trim()) throw new DaemonError(400, 'title required');
    if (body.agent != null) this.agentOf(body.agent);
    const model = modelOf(body.model);
    const quorum = body.quorum === undefined ? undefined : this.quorumOf(body.quorum);
    const taskType = this.taskTypeOf(body.taskType);
    if (quorum && (body as any).parentId) throw new DaemonError(400, 'a subtask cannot run a quorum');
    const now = new Date().toISOString();
    const id = `tk_${Math.random().toString(36).slice(2, 8)}`;
    const kept = this.keepAttachments(id, body.attachments);
    const head = (body.description ?? '').trimEnd();
    const task: Task = {
      id,
      number: Math.max(100, ...this.tasks.map((t) => t.number)) + 1,
      title: body.title.trim(),
      description: kept.length ? `${head}${head ? '\n\n' : ''}Attachments:\n${kept.map((k) => `- ${k}`).join('\n')}` : (body.description ?? ''),
      project: body.project,
      status: body.status ?? 'pending',
      agent: body.agent,
      model,
      effort: body.effort ?? (resolveProfile(this.profileStore, { explicit: body.profile, taskType, cwd: body.project })?.agents[body.agent]?.effort ? ('' as Effort) : 'high'),
      ...(body.profile ? { profile: body.profile } : {}),
      ...(taskType ? { taskType } : {}),
      rank: Math.max(0, ...this.tasks.filter((x) => x.status === (body.status ?? 'pending')).map((x) => x.rank)) + 1,
      station: 'atlas',
      ticketKey: body.ticketKey || null,
      ...(typeof (body as any).urgent === 'boolean' ? { urgent: (body as any).urgent } : {}),
      ...(typeof (body as any).important === 'boolean' ? { important: (body as any).important } : {}),
      ...((body as any).origin ? { origin: (body as any).origin } : {}),
      ...((body as any).parentId ? { parentId: (body as any).parentId } : {}),
      dependsOn: body.dependsOn ?? [],
      ...(quorum ? { quorum } : {}),
      ...(typeof body.inheritBranch === 'boolean' ? { inheritBranch: body.inheritBranch } : {}),
      createdAt: now,
      updatedAt: now,
    };
    this.tasks.push(task);
    this.emit('task.created', { task });
    return structuredClone(task);
  }

  private taskTypeOf(v: unknown): TaskType | undefined {
    if (v == null || v === '') return undefined;
    if (typeof v === 'string' && TASK_TYPES.includes(v as TaskType)) return v as TaskType;
    throw new DaemonError(400, `taskType must be one of ${TASK_TYPES.join(', ')}`);
  }

  /** The same field checks the daemon's PATCH does, so the mock never accepts what the daemon refuses. */
  private validateTaskPatch(patch: Record<string, any>, t: Task) {
    if ('title' in patch) {
      if (typeof patch.title !== 'string') throw new DaemonError(400, 'title must be a string');
      if (!patch.title.trim()) throw new DaemonError(400, 'title must not be empty');
      patch.title = patch.title.trim();
    }
    if ('description' in patch && typeof patch.description !== 'string') throw new DaemonError(400, 'description must be a string');
    if ('model' in patch) {
      patch.model = modelOf(patch.model ?? {});
    }
    if ('agent' in patch) {
      const ids = MOCK_AGENTS.filter((a) => a.id !== 'shell').map((a) => a.id);
      if (patch.agent == null) throw new DaemonError(400, 'agent must not be null');
      if (typeof patch.agent !== 'string' || !ids.includes(patch.agent)) throw new DaemonError(400, `agent must be one of ${ids.join(', ')}`);
    }
    if ('effort' in patch && patch.effort !== '') {
      const levels = agentInfo(typeof patch.agent === 'string' ? patch.agent : t.agent)?.efforts ?? [...ALL_EFFORTS];
      if (typeof patch.effort !== 'string' || !levels.includes(patch.effort as Effort)) throw new DaemonError(400, `effort must be one of ${levels.join(', ')}`);
    }
    if ('ticketKey' in patch && patch.ticketKey != null) {
      if (typeof patch.ticketKey !== 'string') throw new DaemonError(400, 'ticketKey must be a string or null');
      const m = /(?:^|[^A-Za-z0-9_])([A-Za-z][A-Za-z0-9_]{1,})-(\d+)/.exec(patch.ticketKey.toUpperCase());
      if (!m) throw new DaemonError(400, 'ticketKey must look like PROJ-1234');
    }
    if ('profile' in patch && patch.profile != null && patch.profile !== '') {
      if (typeof patch.profile !== 'string') throw new DaemonError(400, 'profile must be a string or null');
      if (patch.profile !== 'none' && !this.profileStore.profiles.some((p) => p.id === patch.profile)) throw new DaemonError(400, `unknown profile ${patch.profile}`);
    }
  }

  private seedProofs(t: Task, now: number) {
    const rows: [string, 'capture' | 'attach', string | undefined, string | undefined, string][] = [
      ['Settings page', 'capture', 'http://localhost:5173/settings', 'The new toggle sits under Connection', PROOF_LIGHT],
      ['Settings page, dark', 'capture', 'http://localhost:5173/settings', 'Same screen in the dark theme', PROOF_DARK],
      ['e2e run', 'attach', undefined, 'Playwright screenshot of the passing test', PROOF_LIGHT],
    ];
    this.proofs.set(
      t.id,
      rows.map(([name, source, url, note, data], i) => ({
        meta: { id: mockProofId(t.id, i), taskId: t.id, name, kind: 'image', mime: 'image/png', size: data.length, source, createdAt: new Date(now - (3 - i) * 60000).toISOString(), note, url, commit: 'a1b2c3d' },
        data,
      })),
    );
  }

  private proofsRoute(method: string, id: string, proof: string | undefined, body: any, qs: URLSearchParams, thumb: boolean): unknown {
    if (!this.tasks.some((x) => x.id === id)) throw new DaemonError(404, `no task ${id}`);
    const task = this.findTask(id);
    const all = this.proofs.get(id) ?? [];
    if (!proof || (method === 'POST' && proof === 'capture')) {
      if (method === 'POST') return this.addProof(task, all, proof === 'capture', body);
      if (method !== 'GET') throw new DaemonError(404, 'not found');
      const hasImages = all.some((p) => p.meta.kind === 'image');
      const priv = this.proofImagesInPr && this.proofRepoPrivate && hasImages;
      const on = qs.get('pr') === '1' && this.proofImagesInPr && !priv;
      const proofs = all.map((p) => {
        const meta = structuredClone(p.meta);
        if (on && this.publishedProofs.has(meta.id)) meta.rawUrl = `https://raw.githubusercontent.com/example/app/overseer-proofs/${id}/${meta.id}.${meta.mime.split('/')[1]}`;
        return meta;
      });
      const lines = proofs.map((p) => `\n- **${p.name}**${p.commit ? ` at \`${p.commit}\`` : ''}${p.url ? `, captured from ${p.url}` : ''}${p.note ? `: ${p.note}` : ''}${p.rawUrl ? `\n\n  ![${p.name}](${p.rawUrl})` : ''}`);
      const out: Record<string, unknown> = { proofs, markdown: `## Visual proof\n${lines.join('')}\n` };
      if (priv) {
        out.privateRepo = true;
        if (qs.get('pr') === '1') out.imageError = PRIVATE_REPO;
      } else if (on && proofs.some((p) => p.kind === 'image' && !p.rawUrl)) {
        out.imageError = this.proofPublishError ? `some proof images are not published, the last approval could not publish them: ${this.proofPublishError}` : 'some proof images are not published: Overseer publishes them when the reviewer approves the task with Approve the PR or Merge the PR';
      }
      return out;
    }
    if (!/^[A-Za-z0-9-]{1,40}$/.test(proof)) throw new DaemonError(404, 'no such proof');
    const hit = all.find((p) => p.meta.id === proof);
    if (!hit) throw new DaemonError(404, 'no such proof');
    if (method === 'DELETE' && !thumb) {
      this.proofs.set(id, all.filter((p) => p !== hit));
      this.emit('task.updated', { task: this.findTask(id) });
      return { deleted: proof };
    }
    if (method !== 'GET') throw new DaemonError(404, 'not found');
    if (thumb && hit.meta.kind !== 'image') return { id: proof, none: true };
    return { id: proof, mime: hit.meta.mime, kind: hit.meta.kind, data: hit.data };
  }

  private addProof(task: Task, all: { meta: Proof; data: string }[], capture: boolean, body: any): unknown {
    let name: string;
    let note: string | undefined;
    let ext = 'png';
    let size = 48_000;
    let dark = false;
    let url: string | undefined;
    if (capture) {
      const c = checkCapture(body);
      if (!this.proofListening.includes(`${c.host}:${c.port}`)) throw new DaemonError(424, `nothing is listening on ${c.host}:${c.port}: start the dev server first`);
      ({ name, note, dark, url } = c);
    } else {
      const a = checkAttach(body, this.proofFiles, task.worktreePath ?? task.project);
      ({ name, note, ext, size } = a);
    }
    const [mime, kind] = mimeOf(ext);
    const n = ++this.proofSeq;
    const meta: Proof = { id: mockProofId(task.id, `n${n}`), taskId: task.id, name, kind, mime, size, source: capture ? 'capture' : 'attach', createdAt: new Date().toISOString(), note, url, commit: 'a1b2c3d' };
    const next = [...all, { meta, data: kind === 'video' ? '' : dark ? PROOF_DARK : PROOF_LIGHT }].slice(-MAX_COUNT);
    this.proofs.set(task.id, next);
    this.emit('task.updated', { task });
    return structuredClone(meta);
  }

  private askingLine(t: Task): boolean {
    return this.lines.some((l) => (l.line.id === t.lineId || (!!t.termId && l.local?.termId === t.termId)) && !!l.local?.needsInput);
  }

  private deliverHeld() {
    for (const m of this.messages) {
      const t = m.held ? this.tasks.find((x) => x.id === m.taskId) : undefined;
      if (!t || this.askingLine(t)) continue;
      m.delivered = true;
      delete m.held;
      this.emit('task.message', { message: m });
    }
  }

  private messagesRoute(method: string, id: string, body: any): unknown {
    const t = this.findTask(id);
    if (method === 'GET') return structuredClone(this.messages.filter((m) => m.taskId === id || m.from === id));
    const text = String(body?.body ?? '').trim();
    if (!text || text.length > 8000) throw new DaemonError(400, 'body must be 1 to 8000 characters');
    const sender = body?.from ? this.findTask(body.from) : null;
    if (sender && sender.project !== t.project) throw new DaemonError(403, `task ${t.id} belongs to another project (${t.project}): agents may only message tasks of their own project. Do not retry.`);
    const live = isRunning(t.status) && !!t.termId;
    const held = this.askingLine(t) ? ASKING : null;
    const m: TaskMessage = {
      id: `msg_${Math.random().toString(36).slice(2, 8)}`,
      taskId: id,
      from: sender?.id ?? null,
      ...(sender ? { fromNumber: sender.number, fromTitle: sender.title } : {}),
      body: text,
      createdAt: new Date().toISOString(),
      delivered: live && !held,
      ...(live && held ? { held } : {}),
    };
    this.messages.push(m);
    this.emit('task.message', { message: m });
    return structuredClone(m);
  }

  private organize(body: any): unknown {
    const projects = body?.project ? [body.project] : [...new Set(this.tasks.filter((t) => !isDone(t.status) && !t.origin?.match(/organizer|session/)).map((t) => t.project))];
    if (!projects.length) throw new DaemonError(409, 'nothing to organize');
    const started: Task[] = [];
    for (const project of projects) {
      if (this.tasks.some((t) => t.origin === 'organizer' && t.project === project && isRunning(t.status))) continue;
      const org = this.createTask({ title: 'Organize board', description: '', project, agent: 'claude', model: '', status: 'in_progress' });
      const task = this.findTask(org.id);
      task.origin = 'organizer';
      task.progress = { done: 1, total: 3, note: 'Classifying tasks' };
      started.push(this.touch(task));
      setTimeout(() => {
        for (const t of this.tasks) if (t.project === project && t.origin !== 'organizer' && t.origin !== 'session' && !isDone(t.status) && typeof t.urgent !== 'boolean') {
          t.urgent = t.important = false;
          this.touch(t);
        }
        task.status = 'completed';
        this.touch(task);
      }, 2500);
    }
    return { started };
  }

  proposals: Proposal[] = [];

  private plan(source: Proposal['source'], taskId?: string): Proposal {
    const now = Date.now();
    const scattered = this.lines.filter((l) => l.line.worktreePath?.startsWith(SCRATCH));
    const actions: Action[] = [{ id: 'a1', kind: 'create_folder', name: 'Scratch', ref: 'f1' }];
    const reasons: Record<string, string> = { a1: 'Several projects live under /srv/scratch with no workspace' };
    for (const repo of [...new Set(scattered.map((l) => l.line.worktreePath!.split('/').slice(0, 4).join('/')))].slice(0, 3)) {
      const id = `a${actions.length + 1}`;
      actions.push({ id, kind: 'create_workspace', path: repo, folder: 'f1' });
      reasons[id] = `${scattered.filter((l) => l.line.worktreePath!.startsWith(repo)).length} sessions in ${repo} belong to no workspace`;
    }
    const push = (a: Omit<Action, 'id'>, why: string) => {
      const id = `a${actions.length + 1}`;
      actions.push({ id, ...a } as Action);
      reasons[id] = why;
    };
    push({ kind: 'move_workspace', workspaceId: 'ws_thesis', folder: 'f_uni' }, 'The thesis is school work, next to compilers and os-labs');
    push({ kind: 'create_group', name: 'PROJ-108xx', lines: ['ln_01', 'ln_02', 'ln_05', 'ln_08'] }, 'Four webshop sessions on PROJ-108xx tickets');
    push({ kind: 'pin', lineId: 'ln_04' }, 'Busy most of the week');
    push({ kind: 'archive_workspace', workspaceId: 'ws_thesis' }, 'Its folder is gone and nothing ran there for 30 days');
    push({ kind: 'hold', lineId: 'ln_10' }, 'Idle for 34 days, holding frees its memory; resume brings it back');
    push({ kind: 'hold', lineId: 'ln_09' }, 'Idle for 31 days');
    push({ kind: 'close', lineId: 'ln_12' }, 'Its worktree folder was deleted');
    push({ kind: 'set_task_status', taskId: 'tk_09', status: 'merged' }, 'Its branch landed in main');
    push({ kind: 'track', lineId: 'ln_07' }, 'Older than the session task window, still has open work');
    const p: Proposal = {
      id: `pr_${now.toString(36)}`,
      version: 1,
      createdAt: new Date(now).toISOString(),
      status: 'pending_review',
      source,
      ...(taskId ? { taskId } : {}),
      summary: source === 'agent' ? 'Grouped the ticket work, filed the scratch repos and parked what has been idle for a month.' : `${this.lines.length} sessions: ${scattered.length} outside any workspace, 2 idle for over 30 days, 1 with a missing folder.`,
      actions,
      pickUp: [
        { lineId: 'ln_03', summary: 'Debounce terminal resize events: 4 files changed, tests pending', why: 'dirty', branch: 'feat/term-resize', edited: 4 },
        { lineId: 'ln_07', summary: 'Install Talos on the node2 node and join the cluster', why: 'todos', branch: 'feat/talos-node2', todos: 3 },
        { lineId: 'ln_09', summary: 'Proofread the remote mode chapter', why: 'recent', branch: 'docs/user-guide' },
      ],
      reasons,
    };
    this.proposals.unshift(p);
    this.emit('organize.proposal', { proposal: structuredClone(p) });
    return p;
  }

  private applyPlan(p: Proposal, ids: string[]): Result[] {
    const refs = new Map<string, string>();
    const results: Result[] = [];
    for (const a of p.actions.filter((x) => ids.includes(x.id))) {
      const prev = p.results?.find((r) => r.actionId === a.id && r.status !== 'failed');
      const r: Result = { actionId: a.id, kind: a.kind, status: prev ? 'skipped' : 'done' };
      if (!prev) {
        try {
          if (a.kind === 'create_folder') refs.set(a.ref!, (this.wsRoute('POST', 'folders', undefined, { name: a.name }) as Folder).id);
          if (a.kind === 'create_workspace') this.wsRoute('POST', 'workspaces', undefined, { path: a.path, folderId: refs.get(a.folder!) ?? a.folder ?? null });
          if (a.kind === 'move_workspace') this.wsRoute('PATCH', 'workspaces', a.workspaceId, { folderId: refs.get(a.folder!) ?? a.folder });
          if (a.kind === 'archive_workspace') this.wsRoute('PATCH', 'workspaces', a.workspaceId, { archived: true });
          if (a.kind === 'create_group') this.wsRoute('POST', 'groups', undefined, { name: a.name, members: a.lines!.map((l) => `line:${l}`) });
          if (a.kind === 'pin') this.lineAction(a.lineId!, 'pin', { pinned: true });
          if (a.kind === 'hold' || a.kind === 'close') {
            const l = this.findLine(a.lineId!);
            if ((a.kind === 'hold' && l.line.state === 'held') || (a.kind === 'close' && l.line.state === 'hung-up')) r.status = 'skipped';
            else if (l.local?.busy) throw new DaemonError(409, 'a turn is in progress');
            else this.lineAction(a.lineId!, a.kind, {});
          }
          if (a.kind === 'set_task_status') this.taskAction('PATCH', a.taskId!, undefined, { status: a.status });
          if (a.kind === 'track' && this.tasks.some((x) => x.lineId === a.lineId)) r.status = 'skipped';
          else if (a.kind === 'track') {
            const l = this.findLine(a.lineId!);
            const made = this.findTask(this.createTask({ title: l.local?.title ?? l.line.branch ?? l.line.id, description: '', project: l.line.worktreePath ?? HOME, agent: l.line.agent, model: '' }).id);
            made.origin = 'session';
            made.lineId = l.line.id;
            this.touch(made);
          }
        } catch (e) {
          r.status = 'failed';
          r.detail = String((e as Error).message ?? e);
        }
      }
      results.push(r);
    }
    p.results = [...(p.results ?? []).filter((x) => !results.some((r) => r.actionId === x.actionId)), ...results];
    p.status = 'applied';
    return results;
  }

  private organizeRoute(method: string, path: string, body: any): unknown {
    let r: RegExpMatchArray | null;
    if (method === 'POST' && path === '/v1/organize/deterministic') return structuredClone(this.plan('deterministic'));
    if (method === 'GET' && path === '/v1/organize/proposals') return structuredClone(this.proposals);
    if (method === 'POST' && path === '/v1/organize/start') {
      const agent = String(body?.agent ?? 'claude');
      const made = this.createTask({ title: 'Organize sessions', description: '', project: HOME, agent, model: body?.model ?? '', status: 'in_progress' });
      const task = this.findTask(made.id);
      task.origin = 'configurator';
      this.touch(task);
      if (this.live)
        setTimeout(() => {
          task.status = 'completed';
          this.touch(task);
          this.plan('agent', task.id);
        }, 2500);
      return { task: structuredClone(task), mcp: agent === 'claude' ? 'configured' : 'manual' };
    }
    if ((r = path.match(/^\/v1\/organize\/proposals\/([^/]+)(\/apply)?$/))) {
      const p = this.proposals.find((x) => x.id === decodeURIComponent(r![1]));
      if (!p) throw new DaemonError(404, `no proposal ${r[1]}`);
      if (method === 'GET' && !r[2]) return structuredClone(p);
      if (method === 'DELETE' && !r[2]) {
        p.status = 'dismissed';
        return { id: p.id, status: p.status };
      }
      if (method === 'POST' && r[2]) {
        const ids: string[] = Array.isArray(body?.actionIds) ? body.actionIds : [];
        const results = this.applyPlan(p, ids);
        this.emit('organize.proposal', { proposal: structuredClone(p) });
        return { proposalId: p.id, results };
      }
    }
    throw new DaemonError(404, `no route ${method} ${path}`);
  }

  private findTask(id: string) {
    const t = this.tasks.find((x) => x.id === id);
    if (!t) throw new DaemonError(404, `unknown task ${id}`);
    return t;
  }

  private touch(t: Task) {
    t.updatedAt = new Date().toISOString();
    this.emit('task.updated', { task: t });
    return structuredClone(t);
  }

  private taskAction(method: string, id: string, action: string | undefined, body: any): unknown {
    const t = this.findTask(id);
    if (!action && method === 'DELETE') {
      this.tasks = this.tasks.filter((x) => x.id !== id);
      this.proofs.delete(id);
      this.emit('task.deleted', { id });
      for (const x of this.tasks) if (x.dependsOn?.includes(id)) {
        x.dependsOn = x.dependsOn.filter((d) => d !== id);
        this.touch(x);
      }
      return {};
    }
    if (!action && method === 'PATCH') {
      const { id: _id, number: _n, ...patch } = body ?? {};
      if (Array.isArray(patch.dependsOn) && patch.dependsOn.includes(id)) throw new DaemonError(400, 'a task cannot depend on itself');
      this.validateTaskPatch(patch, t);
      if (typeof patch.status === 'string') {
        if (t.origin === 'session') {
          if (!SESSION_STATUSES.includes(patch.status)) throw new DaemonError(400, 'a session task follows its session: status must be one of in_progress, in_testing, merged, completed');
        } else if (isRunning(patch.status)) {
          if (!isRunning(t.status) && !t.termId) throw new DaemonError(400, 'use POST /v1/tasks/{id}/start to start a task');
        } else if (!TASK_STATUSES.includes(patch.status)) {
          throw new DaemonError(400, 'status must be one of pending, auto, in_testing, merged, completed');
        }
      }
      if ('quorum' in patch) {
        const quorum = this.quorumOf(patch.quorum);
        if (!isUnstarted(t.status)) throw new DaemonError(409, 'the quorum can only change before the task starts');
        if (quorum) patch.quorum = quorum;
        else {
          delete patch.quorum;
          delete t.quorum;
        }
      }
      if ('agent' in patch) {
        if (patch.agent == null) throw new DaemonError(400, 'agent must not be null');
        patch.agent = this.agentOf(patch.agent);
      }
      if ('taskType' in patch) {
        const ty = this.taskTypeOf(patch.taskType);
        delete patch.taskType;
        if (ty) t.taskType = ty;
        else delete t.taskType;
      }
      Object.assign(t, patch);
      // the daemon omits cleared optionals from the JSON instead of sending null
      if ('ticketKey' in patch && t.ticketKey == null) delete t.ticketKey;
      if ('profile' in patch && (t.profile == null || t.profile === '')) delete t.profile;
      if (t.origin === 'session' && patch.status) t.manualStatus = patch.status;
      return this.touch(t);
    }
    if (action === 'start') {
      if (!body?.inPlace && !t.branch && this.projects.some((p) => p.path === t.project)) {
        const slug = t.title.toLowerCase().replace(/[^a-z0-9]+/g, '-').replace(/^-|-$/g, '').slice(0, 40);
        const w = this.git.createIn(t.project, { branch: `task/${t.number}-${slug}` });
        t.branch = w.branch;
        t.worktreePath = w.path;
      }
      this.startTask(t);
      return this.touch(t);
    }
    if (action === 'review') {
      if (body?.action === 'approve' && (body.merge === true || body.approvePr === true) && !t.termId) throw new DaemonError(409, 'the agent is not running; start the task again');
      const told = body?.action === 'approve' ? body.merge === true || body.approvePr === true : body?.action === 'reject' && !!String(body.message ?? '').trim();
      if (told && t.termId && this.askingLine(t)) throw new DaemonError(409, ASKING);
      const images = body?.action === 'approve' && (body.merge === true || body.approvePr === true) && this.proofImagesInPr && (this.proofs.get(t.id) ?? []).some((p) => p.meta.kind === 'image');
      const imageError = images ? (this.proofRepoPrivate ? PRIVATE_REPO : this.proofPublishError) : null;
      if (images && !imageError) {
        for (const p of this.proofs.get(t.id) ?? []) if (p.meta.kind === 'image') this.publishedProofs.add(p.meta.id);
      }
      t.status = body?.action === 'reject' ? 'in_progress' : 'completed';
      if (body?.action === 'reject') t.progress = { done: 1, total: 5, note: 'Addressing review' };
      const task = this.touch(t);
      return body?.action === 'commit' ? { task, commit: 'a1b2c3d' } : { task, ...(imageError ? { imageError } : {}) };
    }
    return structuredClone(t);
  }

  private startTask(t: Task) {
    t.status = 'in_progress';
    t.progress = { done: 0, total: 5, note: 'Starting' };
    const term = this.spawn({ cwd: t.worktreePath ?? t.project, cmd: [t.agent, ...(this.autoApprove[t.agent] ? AUTO_APPROVE_ARGS[t.agent] ?? [] : []), ...(t.model ? ['--model', t.model] : [])], cols: 120, rows: 32, title: t.title, taskId: t.id }, t.agent);
    t.termId = term.id;
  }

  subscribe(onEvent: (e: DaemonEvent) => void): () => void {
    this.subs.add(onEvent);
    if (this.live && this.timers.length === 0) {
      this.timers.push(setInterval(() => this.tick(), 2500));
      if (this.storm > 0) this.timers.push(setInterval(() => this.stormTick(), 1000 / this.storm));
    }
    return () => {
      this.subs.delete(onEvent);
      if (this.subs.size === 0) this.stop();
    };
  }

  stop() {
    this.review.stop();
    for (const t of this.timers) clearInterval(t);
    this.timers = [];
  }

  private storm = 0;
  private stormSeq = 0;

  stormTick() {
    const n = ++this.stormSeq;
    const l = this.lines[n % this.lines.length];
    switch (n % 4) {
      case 0:
        l.line.lastActivityAt = new Date().toISOString();
        this.emit('line.activity', { lineId: l.line.id });
        break;
      case 1: {
        const t = this.terms[n % this.terms.length];
        this.emit('term.updated', { term: { ...t, title: `${t.title.replace(/ #\d+$/, '')} #${n}` } });
        break;
      }
      case 2: {
        const t = this.tasks[n % this.tasks.length];
        t.updatedAt = new Date().toISOString();
        this.emit('task.updated', { task: structuredClone(t) });
        break;
      }
      default:
        this.emit('line.updated', { line: { ...l.line, lastActivityAt: new Date().toISOString() }, local: l.local });
    }
  }

  tick() {
    this.applyingHolds.clear();
    this.drainQueue();
    // Like the daemon: a pending hold is applied by the scan after the turn ended and only
    // when the agent is not waiting for the user; a busy turn ends on this tick.
    // Like the daemon: a dead line loses its pending hold, a turn or a subagent keeps it waiting,
    // and any other failed predicate drops it after the grace.
    for (const p of this.lines.filter((x) => x.local?.holdPending)) {
      const id = p.line.id;
      if (p.line.state === 'held' || p.line.state === 'hung-up') {
        p.local = { ...p.local, holdPending: undefined };
        this.blockedSince.delete(id);
        this.emit('line.updated', { line: p.line, local: p.local });
      } else if (p.local?.busy) {
        p.local = { ...p.local, busy: false };
        this.emit('line.updated', { line: p.line, local: p.local });
      } else if (p.local?.needsInput || p.local?.subagents) this.blockedSince.delete(id);
      else {
        const failed = Object.entries(this.holdChecks(p)).filter(([, c]) => !c.ok);
        if (failed.length) this.dropBlockedHold(p, failed.map(([name, c]) => ({ name, detail: c.detail })));
        else {
          this.blockedSince.delete(id);
          this.applyingHolds.add(id);
          this.holdNow(p);
        }
      }
    }
    const running = this.tasks.filter((t) => isRunning(t.status));
    const t = running[this.seq % Math.max(1, running.length)];
    if (t?.progress) {
      t.progress = { ...t.progress, done: t.progress.done + 1, note: ['Reading code', 'Implementing', 'Writing tests', 'Running tests', 'Polishing'][t.progress.done % 5] };
      if (t.progress.done >= t.progress.total) {
        t.status = 'in_testing';
        t.progress = { done: t.progress.total, total: t.progress.total };
      }
      this.touch(t);
    }
    const busy = this.lines.filter((l) => l.local?.busy && this.activity[l.line.id]);
    const l = busy[this.seq % Math.max(1, busy.length)];
    if (l) {
      const a = this.activity[l.line.id];
      const steps = a.workLog.map((s) => (s.state === 'running' ? { ...s, state: 'done' as const } : s));
      const cmds = ['Read src/router.rs', 'Edit src/router.rs', 'cargo test router', 'Edit tests/router.rs', 'cargo clippy'];
      steps.push({ kind: 'bash', label: cmds[this.seq % cmds.length], state: 'running', at: new Date().toISOString() });
      this.activity[l.line.id] = { ...a, workLog: steps.slice(-12), status: steps[steps.length - 1].label };
      l.line.lastActivityAt = new Date().toISOString();
      this.emit('line.activity', { lineId: l.line.id });
    }
  }

  async attachTerm(termId: string, onData: (bytes: Uint8Array) => void, onClose?: () => void, onReplay?: (bytes: number) => void): Promise<TermIO> {
    await lag(`ATTACH ${termId}`);
    const term = this.terms.find((t) => t.id === termId);
    if (!term) throw new DaemonError(404, `unknown term ${termId}`);
    const history: string[] = [];
    let live = false;
    const out = (s: string) => void (live ? onData(enc.encode(s)) : history.push(s));
    this.sinks.set(termId, out);
    const agent = term.agent && !isShellId(term.agent) ? term.agent : null;
    const prompt = agent ? '\r\n\x1b[1m>\x1b[0m ' : `\r\n\x1b[32m${term.cwd}\x1b[0m \x1b[2m$\x1b[0m `;
    if (agent) {
      const act = term.lineId ? this.activity[term.lineId] : undefined;
      out(`\x1b[1m${agentInfo(agent)?.name ?? agent}\x1b[0m  \x1b[2m${term.cwd}\x1b[0m\r\n`);
      if (act) {
        for (const s of act.workLog) out(`\r\n\x1b[${s.state === 'running' ? '34' : '2'}m●\x1b[0m ${s.label}`);
        out(`\r\n\r\n${act.lastAssistantText}\r\n`);
      }
    } else {
      out(`\x1b[2mLast login: ${new Date(term.createdAt).toUTCString()} on ttys001\x1b[0m\r\n`);
    }
    out(prompt);
    live = true;
    const replay = enc.encode(history.join(''));
    onReplay?.(replay.length);
    onData(replay);
    let buf = '';
    let closed = false;
    return {
      write: (data) => {
        if (closed) return;
        for (const ch of data) {
          if (ch === '\r') {
            const cmd = buf.trim();
            buf = '';
            if (cmd === 'exit') {
              out('\r\n');
              closed = true;
              onClose?.();
              return;
            }
            out('\r\n' + fakeRun(cmd, agent, term.cwd));
            out(prompt);
          } else if (ch === '\x7f') {
            if (buf) {
              buf = buf.slice(0, -1);
              out('\b \b');
            }
          } else if (ch >= ' ') {
            buf += ch;
            out(ch);
          }
        }
      },
      resize: (cols, rows) => {
        const by = typeof location !== 'undefined' && new URLSearchParams(location.search).has('phone') ? 'phone' : 'desktop';
        if (term.cols === cols && term.rows === rows && term.sizedBy === by) return;
        Object.assign(term, { cols, rows, sizedBy: by });
        this.emit('term.updated', { term: { ...term } });
      },
      close: () => {
        closed = true;
        if (this.sinks.get(termId) === out) this.sinks.delete(termId);
      },
    };
  }

  feed(termId: string, text: string): boolean {
    const sink = this.sinks.get(termId);
    sink?.(text);
    return !!sink;
  }

  private onConn: ((s: ConnState) => void) | null = null;

  async connect(target: HostTarget, onState: (s: ConnState) => void): Promise<void> {
    this.onConn = onState;
    this.target = target;
    this.forwards = [];
    this.unforwarded.clear();
    this.detected = seedPorts(this.terms);
    const saved = target.kind === 'direct' ? this.hosts.find((h) => h.id === target.host) : undefined;
    const resolved =
      target.kind === 'ssh'
        ? `${target.host} → ${target.host}.internal:22 as alice`
        : saved
          ? `${saved.user}@${saved.host}:${saved.port}${saved.jump ? ` via ProxyJump ${saved.jump.user}@${saved.jump.host}:${saved.jump.port}` : ''}`
          : undefined;
    const phases: ConnPhase[] =
      target.kind === 'ssh' ? ['connecting', 'checking', 'installing', 'starting', 'connected'] : target.kind === 'direct' ? ['connecting', 'checking', 'starting', 'connected'] : ['connecting', 'connected'];
    const server = (saved?.host ?? target.host) === 'old-server' ? { running: '0.1.0', installed: '0.2.0', terms: 2, reason: 'hot upgrade: not found' } : undefined;
    for (const phase of phases) {
      onState({ phase, target, resolved, version: server && phase === 'connected' ? server.running : '0.2.0', detail: phase === 'installing' ? 'linux-x86_64 (8.1 MB)' : undefined, server: phase === 'connected' ? server : undefined });
      if (phase === 'connecting' && target.kind === 'ssh') await this.mockPrompts(target, resolved, onState);
      if (phase === 'connecting' && target.kind === 'direct') await this.mockDirect(target, saved, resolved, onState);
      if (phase !== 'connected' && this.delayMs) await new Promise((r) => setTimeout(r, this.delayMs));
      if (target.host === 'unreachable') {
        onState({
          phase: 'error',
          target,
          resolved,
          error: 'ssh: connect to host unreachable port 22: Connection timed out\nkex_exchange_identification: read: Connection reset by peer',
        });
        throw new Error('Connection timed out');
      }
    }
  }

  private async mockPrompts(target: HostTarget, resolved: string | undefined, onState: (s: ConnState) => void) {
    const host = target.host ?? '';
    const ask = (prompt: Omit<NonNullable<ConnState['prompt']>, 'id'>) => {
      const id = ++this.promptSeq;
      onState({ phase: 'connecting', target, resolved, prompt: { id, ...prompt } });
      return new Promise<string | null>((resolve) => this.prompts.set(id, resolve));
    };
    const fail = (error: string) => {
      onState({ phase: 'error', target, resolved, error });
      throw new Error(error);
    };
    if (host.includes('hostkey')) {
      const fingerprint = 'SHA256:p2QAMXNIC1TJYWeIOttrVc98/R1BUFWu3/LiyKgUfQM';
      const answer = await ask({
        kind: 'hostkey',
        host: `${host}.internal (10.0.4.21)`,
        fingerprint,
        text: `The authenticity of host '${host}.internal (10.0.4.21)' can't be established.\nED25519 key fingerprint is ${fingerprint}.\nThis key is not known by any other names.\nAre you sure you want to continue connecting (yes/no/[fingerprint])?`,
      });
      if (answer !== 'yes') fail('Host key verification failed.');
      onState({ phase: 'connecting', target, resolved });
    }
    if (host.includes('secret')) {
      const answer = await ask({ kind: 'secret', text: "Enter passphrase for key '/home/alice/.ssh/id_ed25519':" });
      if (answer === null) fail('alice@' + host + ': Permission denied (publickey).');
      onState({ phase: 'connecting', target, resolved });
    }
  }

  private async mockDirect(target: HostTarget, saved: SavedHost | undefined, resolved: string | undefined, onState: (s: ConnState) => void) {
    const fail = (error: string) => {
      onState({ phase: 'error', target, resolved, error });
      throw new Error(error);
    };
    if (!saved) fail(`no saved host ${target.host}`);
    const host = saved!;
    if (!this.trusted.has(host.id)) {
      const fingerprint = 'SHA256:Jm0d3vN1b8KQ2xXo3c1Q9cB5n0yq8l7s9WbT4f2pE6k';
      const id = ++this.promptSeq;
      const name = host.port === 22 ? host.host : `[${host.host}]:${host.port}`;
      onState({ phase: 'connecting', target, resolved, prompt: { id, kind: 'hostkey', host: name, fingerprint, text: `The authenticity of host '${name}' can't be established.\nKey fingerprint is ${fingerprint}.\nTrust it and connect?` } });
      const answer = await new Promise<string | null>((resolve) => this.prompts.set(id, resolve));
      if (answer !== 'yes') fail(`Host key of ${host.host} not trusted (cancelled)\n(${resolved})`);
      this.trusted.add(host.id);
      onState({ phase: 'connecting', target, resolved });
    }
    if (host.auth === 'password') {
      const id = ++this.promptSeq;
      onState({ phase: 'connecting', target, resolved, prompt: { id, kind: 'secret', text: `Password for ${host.user}@${host.host}:${host.port}:` } });
      const answer = await new Promise<string | null>((resolve) => this.prompts.set(id, resolve));
      if (answer === null) fail(`password for ${host.user}@${host.host}:${host.port}: cancelled`);
      onState({ phase: 'connecting', target, resolved });
    }
  }

  async platform(): Promise<PlatformInfo> {
    if (this.devicePlatform) return { ...this.devicePlatform };
    const phone = typeof location !== 'undefined' && phoneParam(location.search);
    return { os: phone ? 'android' : 'linux', mobile: phone };
  }

  async wake(): Promise<void> {}

  async restartServer(): Promise<void> {
    const target = this.target;
    if (!target) return;
    this.onConn?.({ phase: 'reconnecting', target, attempt: 1, detail: 'restarting the server' });
    if (this.delayMs) await new Promise((r) => setTimeout(r, this.delayMs));
    this.onConn?.({ phase: 'connected', target, version: '0.2.0' });
  }

  keystore: KeystoreState = { passwords: [], oldKey: false };

  async keystoreState(): Promise<KeystoreState> {
    return structuredClone(this.keystore);
  }

  private key: DeviceKey = mockDeviceKey('ed25519', 0);
  private keyGen = 0;

  async deviceKey(): Promise<DeviceKey> {
    return structuredClone(this.key);
  }

  async newDeviceKey(kind: string): Promise<DeviceKey> {
    if (!ROTATE_KINDS.includes(kind)) throw new Error(`unknown key type: ${kind}`);
    this.key = mockDeviceKey(kind, ++this.keyGen, this.key.keys);
    return structuredClone(this.key);
  }

  async forgetPreviousDeviceKey(): Promise<DeviceKey> {
    this.key = { ...this.key, previous: [], previousError: undefined };
    return structuredClone(this.key);
  }

  private keyHost(id: string): { host: SavedHost; who: string; index: number } {
    const index = this.hosts.findIndex((h) => h.id === id);
    if (index < 0) throw new Error(`no saved host ${id}`);
    const host = this.hosts[index];
    return { host, who: `${host.user}@${host.host}`, index };
  }

  private setKeyHost(id: string, patch: Partial<DeviceKeyHost>): void {
    const rest = this.key.hosts.filter((h) => h.id !== id);
    const cur = this.key.hosts.find((h) => h.id === id) ?? { id, sent: false, accepted: [], oldRemoved: false };
    this.key = { ...this.key, hosts: [...rest, { ...cur, ...patch }] };
  }

  async sendDeviceKey(id: string): Promise<DeviceKey> {
    const { host, who, index } = this.keyHost(id);
    const name = `${host.label} ${host.host}`.toLowerCase();
    if (name.includes('offline')) throw new Error(`${host.host} is not paired yet: connect to it once from this phone first`);
    if (host.auth === 'password' && !host.rememberPassword) throw new Error(`cannot sign in to ${who} without a prompt: connect to it once, then send the key`);
    const older = index === 1;
    const accepted = this.key.keys.map((k) => k.kind).filter((k) => !(older && isMldsa(k)));
    if (name.includes('reject')) throw new Error(`${who} did not accept the new key after it was added to ~/.ssh/authorized_keys`);
    this.setKeyHost(id, { sent: true, accepted, oldRemoved: false });
    return structuredClone(this.key);
  }

  async removeOldDeviceKey(id: string): Promise<DeviceKey> {
    const { host, who } = this.keyHost(id);
    if (!this.key.previous.length) throw new Error('no previous key to remove');
    const state = this.key.hosts.find((h) => h.id === id);
    if (!state?.sent || !state.accepted.length) throw new Error(`the new key does not work on ${who} yet: send it first`);
    if (`${host.label} ${host.host}`.toLowerCase().includes('stuck')) throw new Error(`could not remove the old key on ${who}: permission denied`);
    this.setKeyHost(id, { oldRemoved: true });
    return structuredClone(this.key);
  }

  async savedHosts(): Promise<SavedHost[]> {
    return structuredClone(this.hosts);
  }

  async saveHost(host: SavedHost): Promise<SavedHost[]> {
    const h = { ...structuredClone(host), host: host.host.trim(), user: host.user.trim() };
    if (!h.host || /\s/.test(h.host)) throw new Error('the host name is empty or has spaces');
    if (!h.user || /\s/.test(h.user)) throw new Error('the host user is empty or has spaces');
    if (!h.label.trim()) h.label = h.host;
    if (h.jump && !h.jump.host.trim()) h.jump = null;
    if (h.jump && !h.jump.user) h.jump.user = h.user;
    if (!h.id) {
      let n = 1;
      while (this.hosts.some((x) => x.id === `h${n}`)) n++;
      h.id = `h${n}`;
    }
    const i = this.hosts.findIndex((x) => x.id === h.id);
    if (i >= 0) this.hosts[i] = h;
    else this.hosts.push(h);
    return structuredClone(this.hosts);
  }

  async deleteHost(id: string): Promise<SavedHost[]> {
    this.hosts = this.hosts.filter((h) => h.id !== id);
    this.trusted.delete(id);
    return structuredClone(this.hosts);
  }

  async forgetHostKey(id: string): Promise<void> {
    this.trusted.delete(id);
  }

  async copyText(text: string): Promise<void> {
    await globalThis.navigator?.clipboard?.writeText(text);
  }

  async pasteText(): Promise<string> {
    return (await globalThis.navigator?.clipboard?.readText()) ?? '';
  }

  async answerPrompt(id: number, answer: string | null): Promise<void> {
    const resolve = this.prompts.get(id);
    if (!resolve) throw new Error(`no pending prompt ${id}`);
    this.prompts.delete(id);
    resolve(answer);
  }

  async localNetworkStatus(host: string | null = null): Promise<LocalNetworkReport> {
    return { status: 'notApplicable', host, addresses: [], private: false };
  }

  async openLocalNetworkSettings(): Promise<void> {}

  private portsState(added?: Forward[]): PortsState {
    const remote = this.target.kind !== 'local';
    return structuredClone({ remote, detected: this.detected, forwards: remote ? this.forwards : [], ...(added?.length ? { added } : {}) });
  }

  private publishPorts(added?: Forward[]) {
    const s = this.portsState(added);
    for (const w of this.portWatchers) w(s);
  }

  private autoForward(): Forward[] {
    if (this.target.kind === 'local' || !this.portConfig.autoForward) return [];
    const added: Forward[] = [];
    for (const p of this.detected) {
      if (this.portConfig.ignore.includes(p.port) || this.unforwarded.has(p.port) || this.forwards.some((f) => f.remotePort === p.port)) continue;
      const f = this.makeForward(p.port, null, 'auto');
      this.forwards.push(f);
      added.push(f);
    }
    return added;
  }

  private makeForward(remotePort: number, localPort: number | null, source: Forward['source']): Forward {
    const p = this.detected.find((x) => x.port === remotePort);
    let local = localPort ?? remotePort;
    while (localPort === null && this.forwards.some((f) => f.localPort === local)) local++;
    const localAddr = this.portConfig.localhostOnly ? '127.0.0.1' : '0.0.0.0';
    return { remotePort, localPort: local, localAddr, url: `http://localhost:${local}`, source, process: p?.process, pid: p?.pid, termId: p?.termId, project: p?.project };
  }

  watchPorts(onState: (s: PortsState) => void): () => void {
    this.portWatchers.add(onState);
    onState(this.portsState());
    const later = (ms: number, fn: () => void) => this.portTimers.push(setTimeout(fn, this.delayMs ? ms : 0));
    later(800, () => this.publishPorts(this.autoForward()));
    if (this.live) {
      later(9000, () => {
        if (this.detected.some((p) => p.port === 3000)) return;
        const term = this.terms.find((x) => !x.exited) ?? this.terms[0];
        this.detected = [...this.detected, mockPort(3000, 'next-server', term, '0.0.0.0')].sort((a, b) => a.port - b.port);
        this.publishPorts(this.autoForward());
      });
    }
    return () => {
      this.portWatchers.delete(onState);
      if (this.portWatchers.size === 0) {
        for (const x of this.portTimers) clearTimeout(x);
        this.portTimers = [];
      }
    };
  }

  async configurePorts(s: PortSettings): Promise<void> {
    this.portConfig = structuredClone(s);
    this.publishPorts(this.autoForward());
  }

  async forwardPort(remotePort: number, localPort: number | null = null): Promise<Forward> {
    if (this.target.kind === 'local') throw new Error('port forwarding needs a remote host');
    if (this.forwards.some((f) => f.remotePort === remotePort)) throw new Error(`port ${remotePort} is already forwarded`);
    if (localPort !== null && this.forwards.some((f) => f.localPort === localPort)) throw new Error(`bind 127.0.0.1:${localPort}: address already in use`);
    const f = this.makeForward(remotePort, localPort, 'manual');
    this.forwards.push(f);
    this.unforwarded.delete(remotePort);
    this.publishPorts();
    return structuredClone(f);
  }

  private killPortProcess(raw: string, body: any): Port {
    const port = /^\d+$/.test(raw) ? Number(raw) : NaN;
    if (!(port >= 0 && port <= 65535)) throw new DaemonError(400, `bad port ${JSON.stringify(raw)}`);
    const pid = body?.pid;
    if (!Number.isInteger(pid) || pid < 0 || pid > 0xffffffff) throw new DaemonError(400, 'pid (number) required');
    if (body?.confirm !== true) throw new DaemonError(400, 'kill needs {"confirm":true}');
    const p = this.detected.find((x) => x.port === port && x.pid === pid);
    if (!p) throw new DaemonError(404, `no process ${pid} listening on port ${port} in an Overseer terminal`);
    this.detected = this.detected.filter((x) => x !== p);
    this.publishPorts();
    return structuredClone(p);
  }

  async unforwardPort(remotePort: number): Promise<void> {
    this.forwards = this.forwards.filter((f) => f.remotePort !== remotePort);
    this.unforwarded.add(remotePort);
    this.publishPorts();
  }

  async disconnect(): Promise<void> {
    this.stop();
    for (const x of this.portTimers) clearTimeout(x);
    this.portTimers = [];
    for (const x of this.installTimers) clearTimeout(x);
    this.installTimers = [];
  }

  async sshHosts(): Promise<SshHost[]> {
    return [
      { alias: 'devbox', hostName: 'devbox.internal', user: 'alice', port: 22 },
      { alias: 'runner-1', hostName: '10.0.4.21', user: 'ci' },
      { alias: 'gpu', hostName: 'gpu.lab.example.com', user: 'alice', port: 2222 },
    ];
  }
}

function mockPort(port: number, process: string, term: Term | undefined, addr = '127.0.0.1'): Port {
  return {
    port,
    addr,
    pid: (term?.pid ?? 4000) + port % 97,
    process,
    termId: term?.id ?? 'term-0',
    lineId: term?.lineId ?? undefined,
    project: term?.cwd,
    since: new Date().toISOString(),
  };
}

function seedPorts(terms: Term[]): Port[] {
  const live = terms.filter((x) => !x.exited);
  return [mockPort(5173, 'node', live[0] ?? terms[0]), mockPort(8000, 'python3', live[1] ?? terms[0], '0.0.0.0')];
}

function fakeRun(cmd: string, agent: string | null, cwd: string): string {
  if (!cmd) return '';
  if (agent) return `\x1b[2m● Thinking…\x1b[0m\r\nSure. I will ${cmd.replace(/^\w/, (c) => c.toLowerCase())} and report back.\r\n`;
  const [bin] = cmd.split(/\s+/);
  switch (bin) {
    case 'ls':
      return 'Cargo.toml  README.md  app  docs  src  tests\r\n';
    case 'pwd':
      return `${cwd}\r\n`;
    case 'echo':
      return cmd.slice(5) + '\r\n';
    case 'git':
      return 'On branch feat/app\r\nnothing to commit, working tree clean\r\n';
    case 'help':
      return 'Demo shell: ls, pwd, echo, git, exit\r\n';
    default:
      return `zsh: command not found: ${bin}\r\n`;
  }
}

function mockHooks(): HooksStatus {
  const row = (agent: string, name: string, mechanism: 'hooks' | 'plugin' | 'polling', configured: boolean, path?: string, note?: string) => ({
    agent,
    name,
    mechanism,
    cliInstalled: configured,
    configured,
    installed: false,
    current: false,
    ...(path ? { path } : {}),
    ...(note ? { note } : {}),
  });
  return {
    shim: '/home/dev/.overseer/bin/overseer',
    agents: [
      row('claude', 'Claude Code', 'hooks', true, '/home/dev/.claude/settings.json'),
      row('codex', 'Codex', 'hooks', true, '/home/dev/.codex/hooks.json', 'Codex runs new or edited hooks only after you trust them: start codex and choose Review hooks or Trust all at the "Hooks need review" prompt, or run /hooks inside it. codex exec cannot review hooks. Overseer never edits config.toml.'),
      row('gemini', 'Gemini CLI', 'hooks', false, '/home/dev/.gemini/settings.json'),
      row('opencode', 'opencode', 'plugin', true, '/home/dev/.config/opencode/plugins/overseer.js'),
      row('agy', 'Antigravity', 'polling', false, undefined, 'No stable hook file for the Antigravity CLI yet'),
      row('vibe', 'Mistral Vibe', 'hooks', false, '/home/dev/.vibe/hooks.toml', 'Needs Mistral Vibe 3.0 or later. An interrupted turn fires no hook: the line stays busy until the next turn ends.'),
      row('pi', 'Pi', 'plugin', true, '/home/dev/.pi/agent/extensions/overseer.js', 'Pi never asks before it runs a command or edits a file: it has no approval mode. Overseer starts it read-only when a task requires it.'),
      row('maki', 'Maki', 'plugin', true, '/home/dev/.config/maki/init.lua', 'Maki edits files of the project without asking, and its own settings can allow more: Overseer cannot make it ask.'),
    ],
  };
}

const MOCK_DIRS: Record<string, string[]> = {
  '/': ['etc', 'home', 'opt', 'srv', 'tmp', 'usr', 'var'],
  '/home': ['alice'],
  [HOME]: ['.cache', '.config', '.ssh', 'Desktop', 'Documents', 'Downloads', 'Music', 'Pictures', 'infra-lab', 'scratch', 'src'],
  [`${HOME}/Documents`]: ['Github', 'invoices', 'notes'],
  [`${HOME}/Documents/Github`]: ['uni', 'perso', 'work'],
  [`${HOME}/Documents/Github/work`]: ['webshop', 'webshop-docs', 'data-pipelines', 'infra', 'overseer'],
  [`${HOME}/Documents/Github/uni`]: ['compilers', 'os-labs', 'reports'],
  [`${HOME}/Documents/Github/perso`]: ['blog', 'dotfiles', 'homelab', 'raytracer'],
  [`${HOME}/src`]: ['advent-of-code', 'go-playground', 'my-project', 'rust-scratch', 'zig-tests'],
  [`${HOME}/.config`]: ['nvim', 'opencode', 'zed'],
};
const MOCK_GIT = new Set(
  [...Object.values(REPOS).map((r) => r.path), `${HOME}/infra-lab`, `${HOME}/src/advent-of-code`, `${HOME}/src/my-project`, `${HOME}/src/rust-scratch`, `${HOME}/.config/nvim`]
    .concat(['webshop-docs', 'data-pipelines', 'infra'].map((n) => `${HOME}/Documents/Github/work/${n}`))
    .concat(['blog', 'dotfiles', 'homelab', 'raytracer'].map((n) => `${HOME}/Documents/Github/perso/${n}`)),
);

const query = typeof location !== 'undefined' ? new URLSearchParams(location.search) : new URLSearchParams();
const latency = Number(query.get('latency')) || 0;

export interface Faults {
  rate: number;
  on: string;
  hang: string;
  hangMs: number;
}

export const faults: Faults = { rate: Number(query.get('fail')) || 0, on: query.get('failOn') ?? '', hang: query.get('hang') ?? '', hangMs: 30_000 };

export async function inject(what: string, f: Faults = faults, roll: () => number = Math.random) {
  if (f.hang && what.includes(f.hang)) {
    await new Promise((r) => setTimeout(r, f.hangMs));
    throw new DaemonError(0, `${what}: timed out`);
  }
  if (f.rate > 0 && (!f.on || what.includes(f.on)) && roll() < f.rate) throw new DaemonError(503, `${what}: HTTP 503 (injected)`);
}

async function lag(what: string) {
  if (latency) {
    (globalThis as { __sbLog?: string[] }).__sbLog?.push(what);
    await new Promise((r) => setTimeout(r, latency));
  }
  if (faults.rate || faults.hang) await inject(what);
}

function mockDirs(q: URLSearchParams): DirListing {
  const raw = (q.get('path') ?? '').trim();
  if (raw && !raw.startsWith('/') && !raw.startsWith('~')) throw new DaemonError(400, `${raw}: use an absolute path or ~`);
  const path = raw.replace(/^~(?=\/|$)/, HOME).replace(/(.)\/+$/, '$1') || HOME;
  const sub = MOCK_DIRS[path];
  const parent = path === '/' ? null : path.slice(0, path.lastIndexOf('/')) || '/';
  if (!sub && !MOCK_DIRS[parent ?? '']?.includes(path.slice(path.lastIndexOf('/') + 1))) throw new DaemonError(404, `${path}: No such file or directory`);
  const hidden = q.get('hidden') === '1';
  const join = (n: string) => (path === '/' ? `/${n}` : `${path}/${n}`);
  const dirs = (sub ?? [])
    .filter((n) => hidden || !n.startsWith('.'))
    .sort((a, b) => a.toLowerCase().localeCompare(b.toLowerCase()))
    .map((name) => ({ name, path: join(name), git: MOCK_GIT.has(join(name)) }));
  return { path, parent, home: HOME, dirs, truncated: false };
}
