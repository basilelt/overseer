import { withAcp, withAcpWs } from '../session/acp-rows';
import { sidebarItems, type SidebarItem } from '../session/grouping';
import { itemWorkspaces } from '../workspace/workspaces';
import type { HostLink } from './host-link.svelte';

export function itemsOf(link: HostLink): { items: SidebarItem[]; itemWs: Map<string, string> } {
  if (!link.watching) return { items: [], itemWs: new Map() };
  const items = sidebarItems(link.data.lines, link.data.terms, link.data.tasks, {});
  const itemWs = itemWorkspaces(items, link.data, link.ws.workspaces, link.projects);
  return { items: withAcp(items, link.data.acp), itemWs: withAcpWs(itemWs, link.data.acp, link.ws.workspaces) };
}
