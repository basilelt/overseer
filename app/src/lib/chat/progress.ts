import type { ChatEntry, Todo, SubagentSummary } from '../types';
import { elapsedMs } from './agents';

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

export function deriveProgress(entries: ChatEntry[], loadedPlan?: Todo[] | null): RunProgress {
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
  return { steps, done, current, activity, agents, running, failed, startedAt };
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
