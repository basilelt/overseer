import { afterEach, describe, expect, it, vi } from 'vitest';
import { mount, unmount } from 'svelte';
import { app } from '../../state.svelte';
import { FALLBACK_AGENTS } from '../../agents';
import type { Task, TaskMessage } from '../../types';
import TaskDetail from './TaskDetail.svelte';

const task = {
  id: 't1',
  number: 4,
  title: 'Fix it',
  description: '',
  status: 'in_progress',
  project: '/repo',
  agent: 'claude',
  model: '',
  effort: 'high',
  rank: 1,
  station: '',
  createdAt: '2026-11-19T08:00:00Z',
  updatedAt: '2026-11-19T08:00:00Z',
} as Task;

const message = (over: Partial<TaskMessage>): TaskMessage => ({ id: 'm1', taskId: 't1', from: null, body: 'hello', createdAt: '2026-11-19T08:00:00Z', delivered: false, ...over }) as TaskMessage;

const before = { data: app.data, overlayArg: app.overlayArg, agents: app.agents, projects: app.projects };
let comp: Record<string, unknown> | null = null;

afterEach(() => {
  if (comp) unmount(comp);
  comp = null;
  document.body.innerHTML = '';
  vi.restoreAllMocks();
  Object.assign(app, before);
});

async function open(messages: TaskMessage[]): Promise<string> {
  app.data = { ...app.data, tasks: [task] };
  app.overlayArg = 't1';
  app.agents = FALLBACK_AGENTS;
  app.projects = [{ path: '/repo', name: 'repo' }];
  vi.spyOn(app, 'api', 'get').mockReturnValue({ taskMessages: async () => messages } as unknown as typeof app.api);
  comp = mount(TaskDetail, { target: document.body, props: { onclose: () => {} } });
  await vi.waitFor(() => expect(document.body.querySelector('.msg')).not.toBeNull());
  return document.body.querySelector('.msg')!.textContent ?? '';
}

describe('TaskDetail messages', () => {
  it('says why a message is waiting', async () => {
    expect(await open([message({ held: 'the agent is asking you a question' })])).toContain('Sent as soon as it can be: the agent is asking you a question');
  });

  it('says nothing more once the message is delivered', async () => {
    expect(await open([message({ delivered: true, held: 'x' })])).not.toContain('Sent as soon');
  });
});
