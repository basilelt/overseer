import type { DaemonClient } from '../daemon/client';
import type { SysResponse } from './types';

export function systemApi(c: Pick<DaemonClient, 'request'>) {
  return {
    system: (since: number | null, gpu = true) => {
      const q = [since == null ? '' : `since=${since}`, gpu ? '' : 'gpu=0'].filter(Boolean).join('&');
      return c.request<SysResponse>('GET', q ? `/v1/system?${q}` : '/v1/system');
    },
  };
}
