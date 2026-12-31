import type { ChatEntry, Todo, SubagentSummary } from '../types';
import { elapsedMs } from './agents';
import '../i18n/parts/delegation.use';
import { t } from '../i18n.svelte';
import type { Delegation } from '../panel/delegations';
import { acpDelegationState } from '../panel/delegations';

export type StepState = Todo['state'];

export interface PlanStep {
  text: string;
  state: StepState;
  priority?: 'high' | 'medium' | 'low';
}

export interface ProgressAgent {
  id: string;
  name: string;
  description: string;
  state: SubagentSummary['state'];
  background: boolean;
  startedAt: string | null;
  endedAt: string | null;
  tokens: number;
  toolCount: number;
  activity: string | null;
  model?: string;
}

export interface RunProgress {
  steps: PlanStep[];
  done: number;
  current: number;
  activity: string | null;
  agents: ProgressAgent[];
  running: number;
  failed: number;
  startedAt: string | null;
  harness?: string;
  model?: string;
}

export const NO_PROGRESS: RunProgress = {
  steps: [],
  done: 0,
  current: -1,
  activity: null,
  agents: [],
  running: 0,
  failed: 0,
  startedAt: null,
};

export function deriveProgress(entries: ChatEntry[], loadedPlan?: Todo[] | null, delegated: readonly Delegation[] = []): RunProgress {
  let plan: Todo[] | undefined;
  let activity: string | null = null;
  const agents: ProgressAgent[] = [];
  let running = 0;
  let failed = 0;
  let startedAt: string | null = null;
  let turn = 0;
  for (let i = 0; i < entries.length; i++) if (entries[i].kind === 'user') turn = i;
  for (let i = 0; i < entries.length; i++) {
    const e = entries[i];
    if (e.kind === 'user') activity = null;
    if (e.kind === 'todos' && e.todos) plan = e.todos;
    const tool = e.tool;
    if (!tool) continue;
    const a = tool.agent;
    if (a) {
      if (i < turn && a.state !== 'running') continue;
      agents.push({
        id: e.id,
        name: a.type || 'agent',
        description: a.description || tool.label,
        state: a.state,
        background: a.background,
        startedAt: a.startedAt,
        endedAt: a.endedAt,
        tokens: a.tokens,
        toolCount: a.toolCount,
        activity: a.state === 'running' ? a.lastActivity : null,
      });
      if (a.state === 'running') {
        running++;
        if (a.startedAt && (!startedAt || a.startedAt < startedAt)) startedAt = a.startedAt;
      } else if (a.state === 'failed') failed++;
    } else if (tool.state === 'running') activity = tool.label;
  }
  const steps = (loadedPlan ?? plan ?? []).map((s) => ({ text: s.text, state: s.state }));
  let done = 0;
  let current = -1;
  for (let i = 0; i < steps.length; i++) {
    if (steps[i].state === 'completed') done++;
    else if (steps[i].state === 'in_progress' && current < 0) current = i;
  }
  return withDelegated({ steps, done, current, activity, agents, running, failed, startedAt }, delegated, entries[turn]?.kind === 'user' ? iso(entries[turn].at) : null);
}

export function visible(p: RunProgress, busy: boolean, live = true): boolean {
  if (!live) return false;
  if (p.running > 0) return true;
  return busy && p.steps.length > 0 && p.done < p.steps.length;
}

export function segments(steps: PlanStep[], max = 12): StepState[] {
  if (steps.length <= max) return steps.map((s) => s.state);
  const out: StepState[] = [];
  for (let i = 0; i < max; i++) {
    const from = Math.floor((i * steps.length) / max);
    const to = Math.floor(((i + 1) * steps.length) / max);
    let pending = false;
    let active = false;
    for (let j = from; j < to; j++) {
      if (steps[j].state === 'in_progress') active = true;
      else if (steps[j].state === 'pending') pending = true;
    }
    out.push(active ? 'in_progress' : pending ? 'pending' : 'completed');
  }
  return out;
}

export function runElapsed(p: RunProgress, now: number): number {
  const ms = p.startedAt ? now - Date.parse(p.startedAt) : 0;
  return Number.isNaN(ms) ? 0 : Math.max(0, ms);
}

export function agentElapsed(a: ProgressAgent, now: number): number {
  return elapsedMs({ ...a, agentId: null, type: null, lastActivity: null }, now);
}

const iso = (v: string | number | null | undefined): string | null => {
  if (v == null || v === '') return null;
  const ms = typeof v === 'number' ? v : Date.parse(v);
  return Number.isNaN(ms) ? null : new Date(ms).toISOString();
};

export function delegatedAgents(list: readonly Delegation[]): ProgressAgent[] {
  return list.map((d) => {
    if (d.task) {
      const t = d.task;
      const state: SubagentSummary['state'] =
        t.status === 'auto' || t.status === 'in_progress' ? 'running' : t.error && t.error !== 'cancelled' ? 'failed' : 'done';
      return {
        id: `task:${t.id}`,
        name: t.agent,
        description: t.title,
        state,
        background: true,
        startedAt: iso(t.createdAt),
        endedAt: state === 'running' ? null : iso(t.updatedAt),
        tokens: 0,
        toolCount: 0,
        activity: null,
        model: t.model || undefined,
      };
    }
    const s = d.acp;
    const st = acpDelegationState(s);
    const state: SubagentSummary['state'] = st === 'running' || st === 'input' ? 'running' : st === 'failed' ? 'failed' : 'done';
    return {
      id: `acp:${s.id}`,
      name: s.agent,
      description: s.title || s.name || s.agent,
      state,
      background: true,
      startedAt: iso(s.createdAt),
      endedAt: state === 'running' ? null : iso(s.updatedAt),
      tokens: 0,
      toolCount: 0,
      activity: st === 'input' ? t('delegation.acp.input') : null,
    };
  });
}

export function withDelegated(p: RunProgress, delegated: readonly Delegation[], turnStart: string | null = null): RunProgress {
  if (!delegated.length) return p;
  const rows = delegatedAgents(delegated).filter((a) => a.state === 'running' || !turnStart || !a.endedAt || a.endedAt >= turnStart);
  const have = new Set(p.agents.map((a) => a.id));
  const extra = rows.filter((a) => !have.has(a.id));
  const running = p.running + extra.filter((a) => a.state === 'running').length;
  const failed = p.failed + extra.filter((a) => a.state === 'failed').length;
  let startedAt = p.startedAt;
  for (const a of extra) if (a.state === 'running' && a.startedAt && (!startedAt || a.startedAt < startedAt)) startedAt = a.startedAt;
  return { ...p, agents: [...p.agents, ...extra], running, failed, startedAt };
}
