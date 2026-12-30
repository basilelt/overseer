import { acpRoutes } from '../acp/routes';
import { describe, expect, it } from 'vitest';
import { api } from './api';
import type { DaemonClient } from './client';
import { feedbackApi } from '../feedback/feedback-api';
import { portsApi } from '../ports/ports-api';
import { systemApi } from '../system/api';
import { usageApi } from '../usage/api';

const capture = () => {
  const calls: unknown[][] = [];
  const c = { request: async (...a: unknown[]) => void calls.push(a) } as unknown as DaemonClient;
  return { calls, c };
};

describe('daemon routes spelled by the app', () => {
  it('asks for the usage of a range, grouped, with the timezone', async () => {
    const { calls, c } = capture();
    const a = usageApi(c);
    await a.usage('7d', 'project', 120);
    await a.usage('30d', 'session', -330, 'L1');
    await a.usage('today', 'agent', 0, undefined, true);
    expect(calls).toEqual([
      ['GET', '/v1/usage?range=7d&by=project&tzOffset=120'],
      ['GET', '/v1/usage?range=30d&by=session&tzOffset=-330&line=L1'],
      ['GET', '/v1/usage?range=today&by=agent&tzOffset=0&claudeLimits=1'],
    ]);
  });

  it('asks for Claude limits only when enabled', async () => {
    const { calls, c } = capture();
    await usageApi(c).usage('today', 'agent', 0);
    expect(String(calls[0][1])).not.toContain('claudeLimits');
  });

  it('tails the server log', async () => {
    const { calls, c } = capture();
    await api(c).logs(300);
    expect(calls).toEqual([['GET', '/v1/logs?tail=300']]);
  });

  it('polls the system monitor from the last sample', async () => {
    const { calls, c } = capture();
    await systemApi(c).system(null);
    await systemApi(c).system(1700);
    expect(calls).toEqual([['GET', '/v1/system'], ['GET', '/v1/system?since=1700']]);
  });

  it('reports the theme', async () => {
    const { calls, c } = capture();
    await api(c).reportTheme({ theme: 'dark' });
    expect(calls).toEqual([['POST', '/v1/theme', { theme: 'dark' }]]);
  });

  it('confirms a port kill with the process id', async () => {
    const { calls, c } = capture();
    await portsApi(c).killPort(5173, 4242);
    expect(calls).toEqual([['POST', '/v1/ports/5173/kill', { pid: 4242, confirm: true }]]);
  });

  it('starts and files feedback', async () => {
    const { calls, c } = capture();
    await feedbackApi(c).startFeedback({ agent: 'claude' });
    await feedbackApi(c).directFeedback({ repo: 'o/r' });
    expect(calls).toEqual([['POST', '/v1/feedback/start', { agent: 'claude' }], ['POST', '/v1/feedback/direct', { repo: 'o/r' }]]);
  });

  it('spells the ACP routes with encoded ids and query', async () => {
    const { calls, c } = capture();
    const a = acpRoutes(c);
    await a.acpAgents();
    await a.acpSessions();
    await a.acpSession('a b/c');
    await a.acpStart({ agent: 'goose', cwd: '/w x', text: 'hi' });
    await a.acpDelete('s1');
    await a.acpEvents('s1', 7, 25000);
    await a.acpEvents('s1');
    await a.acpPrompt('s1', 'héllo');
    await a.acpCancel('s1');
    await a.acpStop('s1');
    await a.acpResume('s1');
    await a.acpAuthenticate('s1', 'key');
    await a.acpConfig('s1', { modeId: 'plan' });
    await a.acpPermission('s1', 'p 1', { optionId: 'allow' });
    await a.acpPermission('s1', 'p2', { cancelled: true });
    expect(calls).toEqual([
      ['GET', '/v1/acp/agents'],
      ['GET', '/v1/acp/sessions'],
      ['GET', '/v1/acp/sessions/a%20b%2Fc'],
      ['POST', '/v1/acp/sessions', { agent: 'goose', cwd: '/w x', text: 'hi' }],
      ['DELETE', '/v1/acp/sessions/s1'],
      ['GET', '/v1/acp/sessions/s1/events?after=7&wait=25000'],
      ['GET', '/v1/acp/sessions/s1/events?after=0&wait=0'],
      ['POST', '/v1/acp/sessions/s1/prompt', { text: 'héllo' }],
      ['POST', '/v1/acp/sessions/s1/cancel'],
      ['POST', '/v1/acp/sessions/s1/stop'],
      ['POST', '/v1/acp/sessions/s1/resume'],
      ['POST', '/v1/acp/sessions/s1/authenticate', { methodId: 'key' }],
      ['POST', '/v1/acp/sessions/s1/config', { modeId: 'plan' }],
      ['POST', '/v1/acp/sessions/s1/permissions/p%201', { optionId: 'allow' }],
      ['POST', '/v1/acp/sessions/s1/permissions/p2', { cancelled: true }],
    ]);
  });
});
