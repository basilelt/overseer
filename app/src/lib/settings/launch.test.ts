import { afterEach, describe, expect, it } from 'vitest';
import type { AgentInfo } from '../types';
import { launchDefaults } from './launch';
import { settings } from './settings.svelte';

const agents = [
  { id: 'claude', name: 'Claude', installed: true, models: [], efforts: ['low', 'high'] },
  { id: 'codex', name: 'Codex', installed: true, models: [], efforts: ['low'] },
] as unknown as AgentInfo[];
const before = { defaultAgent: settings.defaultAgent, defaultModel: settings.defaultModel, defaultEffort: settings.defaultEffort };

afterEach(() => Object.assign(settings, before));

describe('launchDefaults', () => {
  it('applies the model and effort to the default agent only', () => {
    Object.assign(settings, { defaultAgent: 'claude', defaultModel: 'opus', defaultEffort: 'high' });
    expect(launchDefaults('claude', agents)).toEqual({ agent: 'claude', model: 'opus', effort: 'high' });
    expect(launchDefaults('codex', agents)).toEqual({ agent: 'codex', model: undefined, effort: undefined });
  });

  it('drops an unsupported effort and an empty model', () => {
    Object.assign(settings, { defaultAgent: 'codex', defaultModel: '', defaultEffort: 'high' });
    expect(launchDefaults('codex', agents)).toEqual({ agent: 'codex', model: undefined, effort: undefined });
    expect(launchDefaults('codex', [])).toEqual({ agent: 'codex', model: undefined, effort: undefined });
  });
});
