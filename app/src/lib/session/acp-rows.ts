import type { AcpRow, Workspace } from '../types';
import { workspaceAt } from '../workspace/workspaces';
import type { SidebarItem } from './grouping';

const ACP = 'acp:';

export const acpKey = (id: string): string => `${ACP}${id}`;
export const isAcpKey = (key: string | null | undefined): boolean => !!key?.startsWith(ACP);

export const acpWaits = (r: AcpRow): boolean => !!r.needsInput || r.state === 'auth_required';

export const acpName = (r: AcpRow): string => r.name || r.agent;
export const acpTitle = (r: AcpRow): string => r.title?.trim() || acpName(r);

export function waitingRow(key: string, rows: AcpRow[] | undefined): AcpRow | undefined {
  return rows?.find((r) => acpKey(r.id) === key && acpWaits(r));
}

export function withAcp(items: SidebarItem[], rows: AcpRow[] | undefined): SidebarItem[] {
  const waiting = rows?.filter(acpWaits);
  if (!waiting?.length) return items;
  return [
    ...items,
    ...waiting.map((r): SidebarItem => ({ key: acpKey(r.id), kind: r.agent, group: 'needs_input', state: 'attention', title: acpTitle(r), at: new Date(r.updatedAt ?? 0).toISOString() })),
  ];
}

export function withAcpWs(itemWs: Map<string, string>, rows: AcpRow[] | undefined, workspaces: Workspace[]): Map<string, string> {
  const waiting = rows?.filter(acpWaits);
  if (!waiting?.length) return itemWs;
  const out = new Map(itemWs);
  for (const r of waiting) {
    const w = workspaceAt(r.cwd, workspaces);
    if (w) out.set(acpKey(r.id), w.id);
  }
  return out;
}
