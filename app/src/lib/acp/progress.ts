import type { Delegation } from '../panel/delegations';
import { NO_PROGRESS, withDelegated, type PlanStep, type ProgressAgent, type RunProgress, type StepState } from '../chat/progress';
import type { SubagentSummary } from '../types';
import type { AcpView, Block } from './reduce';
import type { AcpPlanEntry, AcpSession, AcpToolCall } from './types';

type ToolBlock = Extract<Block, { kind: 'tool' }>;

const STATES: Record<string, StepState> = { pending: 'pending', in_progress: 'in_progress', completed: 'completed' };
const PRIORITIES = new Set(['high', 'medium', 'low']);

const str = (v: unknown): string => (typeof v === 'string' ? v.trim() : '');

function inputOf(call: AcpToolCall): Record<string, unknown> {
  const raw = call.rawInput;
  return raw && typeof raw === 'object' ? (raw as Record<string, unknown>) : {};
}

export function delegateOf(call: AcpToolCall): { type: string; description: string; model: string } | null {
  const i = inputOf(call);
  const type = str(i.subagent_type) || str(i.subagentType) || str(i.agent_type);
  if (!type) return null;
  return { type, description: (str(i.description) || str(i.prompt)).slice(0, 120) || str(call.title) || type, model: str(i.model) };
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
    const text = str(e?.content);
    if (!text) continue;
    const step: PlanStep = { text, state: (Object.hasOwn(STATES, e.status) ? STATES[e.status] : 'pending') };
    if (e.priority && PRIORITIES.has(e.priority)) step.priority = e.priority;
    out.push(step);
  }
  return out;
}

export function harnessOf(s: AcpSession | null | undefined): { harness?: string; model?: string } {
  if (!s) return {};
  const harness = str(s.agentInfo?.name) || str(s.name) || str(s.agent);
  const id = s.models?.currentModelId;
  const model = str(s.models?.availableModels?.find((m) => m.modelId === id)?.name) || str(id);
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
        state: a.state,
        background: false,
        startedAt: a.startedAt,
        endedAt: a.endedAt,
        tokens: 0,
        toolCount: 0,
        activity: null,
        model: d.model || undefined,
      });
      if (a.state === 'running') {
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
  const p: RunProgress = { ...NO_PROGRESS, steps, done, current, activity, agents, running, failed, startedAt };
  const h = harnessOf(session);
  if (h.harness) p.harness = h.harness;
  if (h.model) p.model = h.model;
  return withDelegated(p, delegated);
}
