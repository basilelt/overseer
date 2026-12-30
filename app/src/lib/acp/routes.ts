import type { DaemonClient } from '../daemon/client';
import type { AcpAgent, AcpEventsPage, AcpSession, NewAcpSession } from './types';

const enc = encodeURIComponent;
const acp = (id: string, tail = '') => `/v1/acp/sessions/${enc(id)}${tail}`;

export function acpRoutes(c: DaemonClient) {
  return {
    acpAgents: () => c.request<AcpAgent[]>('GET', '/v1/acp/agents'),
    acpSessions: () => c.request<AcpSession[]>('GET', '/v1/acp/sessions'),
    acpSession: (id: string) => c.request<AcpSession>('GET', acp(id)),
    acpStart: (s: NewAcpSession) => c.request<AcpSession>('POST', '/v1/acp/sessions', s),
    acpDelete: (id: string) => c.request<{ ok: true }>('DELETE', acp(id)),
    acpEvents: (id: string, after = 0, wait = 0) => c.request<AcpEventsPage>('GET', acp(id, `/events?after=${after}&wait=${wait}`)),
    acpPrompt: (id: string, text: string) => c.request<{ turn: number }>('POST', acp(id, '/prompt'), { text }),
    acpCancel: (id: string) => c.request<{ ok: true; cancelling: boolean; unsent?: string }>('POST', acp(id, '/cancel')),
    acpStop: (id: string) => c.request<{ ok: true }>('POST', acp(id, '/stop')),
    acpResume: (id: string) => c.request<AcpSession>('POST', acp(id, '/resume')),
    acpAuthenticate: (id: string, methodId: string) => c.request<unknown>('POST', acp(id, '/authenticate'), { methodId }),
    acpConfig: (id: string, cfg: { modeId: string } | { modelId: string } | { configId: string; value: unknown }) => c.request<{ ok: true }>('POST', acp(id, '/config'), cfg),
    acpPermission: (id: string, reqId: string, answer: { optionId: string } | { cancelled: true }) => c.request<unknown>('POST', acp(id, `/permissions/${enc(reqId)}`), answer),
  };
}

export type AcpApi = ReturnType<typeof acpRoutes>;
