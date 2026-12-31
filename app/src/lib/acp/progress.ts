import type { Delegation } from '../panel/delegations';
import { NO_PROGRESS, withDelegated, type PlanStep, type ProgressAgent, type RunProgress, type StepState } from '../chat/progress';
import type { SubagentSummary } from '../types';
import { clip, isObj, MAX_AGENTS, MAX_PLAN, MAX_PLAN_TEXT } from './limits';
import type { AcpView, Block } from './reduce';
import type { AcpPlanEntry, AcpSession, AcpToolCall } from './types';

type ToolBlock = Extract<Block, { kind: 'tool' }>;

const STATES = new Map<string, StepState>([['pending', 'pending'], ['in_progress', 'in_progress'], ['completed', 'completed']]);
const PRIORITIES = new Set(['high', 'medium', 'low']);

const str = (v: unknown): string => (typeof v === 'string' ? clip(v, 4000).trim() : '');

function inputOf(call: AcpToolCall): Record<string, unknown> {
  return isObj(call.rawInput) ? call.rawInput : {};
}

export function delegateOf(call: AcpToolCall): { type: string; description: string; model: string } | null {
  const i = inputOf(call);
  const type = str(i.subagent_type) || str(i.subagentType) || str(i.agent_type);
  if (!type) return null;
  return { type: type.slice(0, 80), description: (str(i.description) || str(i.prompt)).slice(0, 120) || str(call.title) || type, model: str(i.model) };
}

function stateOf(call: AcpToolCall): SubagentSummary['state'] {
  return call.status === 'failed' ? 'failed' : call.status === 'completed' ? 'done' : 'running';
}

const iso = (ms: number | undefined): string | null => (typeof ms === 'number' && Number.isFinite(ms) ? new Date(ms).toISOString() : null);

export function agentSummary(b: ToolBlock): SubagentSummary | null {
  const d = delegateOf(b.call);
  if (!d) return null;
  return {
    agentId: null,
    type: d.type,
    description: d.description,
    state: stateOf(b.call),
    background: false,
    startedAt: iso(b.at),
    endedAt: iso(b.endAt),
    tokens: 0,
    toolCount: 0,
    lastActivity: null,
  };
}

export function planSteps(plan: AcpPlanEntry[] | null | undefined): PlanStep[] {
  if (!Array.isArray(plan)) return [];
  const out: PlanStep[] = [];
  for (const e of plan) {
    if (!isObj(e)) continue;
    const text = clip(str(e.content), MAX_PLAN_TEXT);
    if (!text) continue;
    const step: PlanStep = { text, state: (typeof e.status === 'string' && STATES.get(e.status)) || 'pending' };
    if (typeof e.priority === 'string' && PRIORITIES.has(e.priority)) step.priority = e.priority as PlanStep['priority'];
    out.push(step);
    if (out.length >= MAX_PLAN) break;
  }
  return out;
}

export function harnessOf(s: AcpSession | null | undefined): { harness?: string; model?: string } {
  if (!isObj(s)) return {};
  const info = isObj(s.agentInfo) ? s.agentInfo : undefined;
  const harness = str(info?.name) || str(s.name) || str(s.agent);
  const models = isObj(s.models) ? s.models : undefined;
  const id = models?.currentModelId;
  const list = Array.isArray(models?.availableModels) ? models.availableModels : [];
  const hit = list.find((m) => isObj(m) && m.modelId === id);
  const model = str(isObj(hit) ? hit.name : undefined) || str(id);
  return { harness: harness || undefined, model: model || undefined };
}

export function acpProgress(view: AcpView, session?: AcpSession | null, delegated: readonly Delegation[] = []): RunProgress {
  const blocks = view.blocks;
  let from = 0;
  for (let i = blocks.length - 1; i >= 0; i--)
    if (blocks[i].kind === 'user') {
      from = i;
      break;
    }
  const live = !session || session.state === 'busy' || (session.state === 'ready' && view.busy);
  const agents: ProgressAgent[] = [];
  let activity: string | null = null;
  let running = 0;
  let failed = 0;
  let startedAt: string | null = null;
  for (let i = from; i < blocks.length; i++) {
    const b = blocks[i];
    if (b.kind !== 'tool') continue;
    const a = agentSummary(b);
    if (a) {
      const d = delegateOf(b.call)!;
      agents.push({
        id: b.id,
        name: a.type ?? 'agent',
        description: a.description,
        state: a.state === 'running' && !live ? 'stopped' : a.state,
        background: false,
        startedAt: a.startedAt,
        endedAt: a.endedAt,
        tokens: 0,
        toolCount: 0,
        activity: null,
        model: d.model || undefined,
      });
      if (a.state === 'running' && live) {
        running++;
        if (a.startedAt && (!startedAt || a.startedAt < startedAt)) startedAt = a.startedAt;
      } else if (a.state === 'failed') failed++;
    } else if (b.call.status !== 'completed' && b.call.status !== 'failed') activity = str(b.call.title) || null;
  }
  const steps = planSteps(view.plan ?? session?.plan);
  let done = 0;
  let current = -1;
  for (let i = 0; i < steps.length; i++) {
    if (steps[i].state === 'completed') done++;
    else if (steps[i].state === 'in_progress' && current < 0) current = i;
  }
  const p: RunProgress = { ...NO_PROGRESS, steps, done, current, activity, agents: agents.length > MAX_AGENTS ? agents.slice(-MAX_AGENTS) : agents, running, failed, startedAt };
  const h = harnessOf(session);
  if (h.harness) p.harness = h.harness;
  if (h.model) p.model = h.model;
  const first = blocks[from];
  return withDelegated(p, delegated, first?.kind === 'user' ? iso(first.at) : null);
}
