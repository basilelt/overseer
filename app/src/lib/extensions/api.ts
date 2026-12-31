import type { DaemonClient } from '../daemon/client';
import type { ExtInfo, UiNode } from './types';

const enc = encodeURIComponent;

export function extensionsApi(c: Pick<DaemonClient, 'request'>) {
  return {
    install: (path: string, replace?: { replace: true; id: string; keepData: boolean; shown?: string }) => c.request<ExtInfo>('POST', '/v1/extensions/install', { path, ...replace }),
    enable: (id: string, capabilities: string[]) => c.request<ExtInfo>('POST', `/v1/extensions/${enc(id)}/enable`, { capabilities }),
    disable: (id: string) => c.request<ExtInfo>('POST', `/v1/extensions/${enc(id)}/disable`),
    remove: (id: string) => c.request('DELETE', `/v1/extensions/${enc(id)}`),
    log: (id: string) => c.request<{ log: string }>('GET', `/v1/extensions/${enc(id)}/log`),
    runCommand: (id: string, command: string) => c.request<{ result: unknown }>('POST', `/v1/extensions/${enc(id)}/commands/${enc(command)}`, {}),
    render: (id: string, panel: string) => c.request<{ ui: UiNode }>('POST', `/v1/extensions/${enc(id)}/panels/${enc(panel)}/render`, {}),
    action: (id: string, panel: string, action: string, value: unknown, inputs: Record<string, string>) =>
      c.request<{ ui: UiNode | null }>('POST', `/v1/extensions/${enc(id)}/panels/${enc(panel)}/action`, { action, value, inputs }),
  };
}
