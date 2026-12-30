import { findAgent } from '../agents';
import type { AgentInfo } from '../types';
import { settings } from './settings.svelte';

export function launchDefaults(agentId: string, agents: AgentInfo[]) {
  const same = agentId === settings.defaultAgent;
  return {
    agent: agentId,
    model: same ? settings.defaultModel || undefined : undefined,
    effort: same && findAgent(agents, agentId)?.efforts?.includes(settings.defaultEffort) ? settings.defaultEffort : undefined,
  };
}
