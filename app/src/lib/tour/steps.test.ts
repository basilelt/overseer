import { describe, expect, it } from 'vitest';
import { compareVersions, keyAction, modeFor, seenVersion, STEPS, stepsFor, targetOf, TOUR_VERSION, visibleSteps, type Step } from './steps';

const steps: Step[] = [
  { id: 'host', targets: ['host'], since: '0.15' },
  { id: 'notify', targets: ['hooks', 'settings'], since: '0.15' },
  { id: 'palette', targets: ['palette'], since: '0.15', center: true },
  { id: 'review', targets: ['review'], since: '0.17' },
];

describe('tour steps', () => {
  it('skips steps whose targets are missing', () => {
    const has = (n: string) => n === 'host';
    expect(visibleSteps(steps, has).map((s) => s.id)).toEqual(['host', 'palette']);
  });

  it('keeps every step when all targets are present', () => {
    expect(visibleSteps(STEPS, () => true)).toHaveLength(STEPS.filter((s) => !s.phoneOnly).length);
  });

  it('falls back to the next target in order', () => {
    expect(targetOf(steps[1], (n) => n === 'settings')).toBe('settings');
    expect(targetOf(steps[1], () => true)).toBe('hooks');
    expect(targetOf(steps[1], () => false)).toBeNull();
  });

  it('has unique ids and a minor or major release version on every step', () => {
    expect(new Set(STEPS.map((s) => s.id)).size).toBe(STEPS.length);
    expect(STEPS.every((s) => /^\d+\.\d+$/.test(s.since) && compareVersions(s.since, TOUR_VERSION) <= 0)).toBe(true);
  });

  it('takes the newest step version as the tour version', () => {
    expect(STEPS.some((s) => s.since === TOUR_VERSION)).toBe(true);
  });

  it('points the quorum step at its control', () => {
    const step = STEPS.find((s) => s.id === 'quorum')!;
    expect(step.since).toBe('0.36');
    expect(targetOf(step, (n) => n === 'quorum' || n === 'kanban')).toBe('quorum');
    expect(targetOf(step, (n) => n === 'kanban')).toBe('kanban');
  });

  it('points the task type step at the type field, else at the board', () => {
    const step = STEPS.find((s) => s.id === 'taskType')!;
    expect(step.since).toBe('0.36');
    expect(targetOf(step, (n) => n === 'task-type' || n === 'kanban')).toBe('task-type');
    expect(targetOf(step, (n) => n === 'kanban')).toBe('kanban');
  });

  it('points the recordBug step at its control', () => {
    expect(STEPS.find((s) => s.id === 'recordBug')?.targets).toEqual(['palette']);
  });

  it('points the lidClosed step at its control', () => {
    const step = STEPS.find((s) => s.id === 'lidClosed')!;
    expect(targetOf(step, (n) => n === 'lid-closed' || n === 'settings')).toBe('lid-closed');
    expect(targetOf(step, (n) => n === 'settings')).toBe('settings');
  });

  it('skips the keyboard shortcut step on a phone and keeps it elsewhere', () => {
    const ids = (phone: boolean) => visibleSteps(STEPS, () => true, phone).map((s) => s.id);
    expect(ids(false)).toContain('paletteKey');
    expect(ids(true)).not.toContain('paletteKey');
    expect(ids(true)).toContain('palette');
    expect(visibleSteps(STEPS, () => true, true)).toHaveLength(STEPS.filter((s) => !s.desktopOnly).length);
  });

  it('points the agent install step at the + that starts sessions, else at the palette', () => {
    const step = STEPS.find((s) => s.id === 'installAgent')!;
    expect(step.since).toBe('0.36');
    expect(targetOf(step, (n) => n === 'new-session' || n === 'palette')).toBe('new-session');
    expect(targetOf(step, (n) => n === 'palette')).toBe('palette');
  });

  it('points the Pi and Maki step at the + that starts sessions, else at the palette', () => {
    const step = STEPS.find((s) => s.id === 'piMaki')!;
    expect(step.targets).toEqual(['new-session', 'palette']);
    expect(step.since).toBe(TOUR_VERSION);
  });

  it('points the Mistral Vibe step at the + that starts sessions, else at the palette', () => {
    const step = STEPS.find((s) => s.id === 'mistralVibe')!;
    expect(step.since).toBe('0.36');
    expect(targetOf(step, (n) => n === 'new-session' || n === 'palette')).toBe('new-session');
    expect(targetOf(step, (n) => n === 'palette')).toBe('palette');
  });

  it('points the cost step at the session cost line, else at the side panel', () => {
    const step = STEPS.find((s) => s.id === 'cost')!;
    expect(step.since).toBe('0.36');
    expect(targetOf(step, (n) => n === 'session-cost' || n === 'panel')).toBe('session-cost');
    expect(targetOf(step, (n) => n === 'panel')).toBe('panel');
  });

  it('points the agentTasks step at its switch, else at the settings', () => {
    const step = STEPS.find((s) => s.id === 'agentTasks')!;
    expect(step.since).toBe('0.36');
    expect(targetOf(step, (n) => n === 'agent-tasks' || n === 'settings')).toBe('agent-tasks');
    expect(targetOf(step, (n) => n === 'settings')).toBe('settings');
  });

  it('points the sticky notes step at a session note button, else at the sidebar', () => {
    const step = STEPS.find((s) => s.id === 'stickyNotes')!;
    expect(step.since).toBe('0.36');
    expect(targetOf(step, (n) => n === 'session-notes' || n === 'workspaces')).toBe('session-notes');
    expect(targetOf(step, (n) => n === 'workspaces')).toBe('workspaces');
  });

  it('points the review map step at the map switch, else at the review', () => {
    const step = STEPS.find((s) => s.id === 'reviewMap')!;
    expect(step.since).toBe('0.36');
    expect(targetOf(step, (n) => n === 'review-map' || n === 'review')).toBe('review-map');
    expect(targetOf(step, (n) => n === 'review')).toBe('review');
    expect(targetOf(step, (n) => n === 'palette' || n === 'workspaces')).toBe('palette');
  });

  it('keeps the review map step in What\'s new with no session open, on desktop and phone', () => {
    const whatsNew = stepsFor('whatsNew', '0.35');
    const desktop = new Set(['palette', 'settings', 'workspaces', 'host']);
    const phone = new Set(['workspaces', 'host']);
    expect(visibleSteps(whatsNew, (n) => desktop.has(n)).map((s) => s.id)).toContain('reviewMap');
    expect(visibleSteps(whatsNew, (n) => phone.has(n)).map((s) => s.id)).toContain('reviewMap');
  });

  it('shows the subjects, source control and review map steps to users who saw 0.35, subjects on the open workspace or else the sidebar', () => {
    expect(modeFor('0.35')).toBe('whatsNew');
    expect(stepsFor('whatsNew', '0.35').map((s) => s.id)).toEqual(['subjects', 'sourceControl', 'reviewMap', 'lidClosed', 'recordBug', 'quorum', 'installAgent', 'mistralVibe', 'cost', 'taskType', 'agentTasks', 'hosts', 'stickyNotes', 'panelGit', 'reviewKeys', 'quorumAnyAgent', 'usageAgents', 'feedbackCli', 'taskEdit', 'limitPace', 'workspaceCheckout', 'deviceKey', 'crossAgent', 'runProgress', 'systemGpu', 'extensions', 'kittyGraphics', 'visualProof', 'voice', 'acp', 'piMaki']);
    const step = STEPS.find((s) => s.id === 'subjects')!;
    expect(targetOf(step, (n) => n === 'subjects' || n === 'workspaces')).toBe('subjects');
    expect(targetOf(step, (n) => n === 'workspaces')).toBe('workspaces');
    const sc = STEPS.find((s) => s.id === 'sourceControl')!;
    expect(targetOf(sc, (n) => n === 'git-button' || n === 'palette')).toBe('git-button');
    expect(targetOf(sc, (n) => n === 'palette')).toBe('palette');
  });

  it('shows the one-click update, subjects and source control and review map steps to users who saw 0.34', () => {
    expect(stepsFor('whatsNew', '0.34').map((s) => s.id)).toEqual(['autoUpdate', 'subjects', 'sourceControl', 'reviewMap', 'lidClosed', 'recordBug', 'quorum', 'installAgent', 'mistralVibe', 'cost', 'taskType', 'agentTasks', 'hosts', 'stickyNotes', 'panelGit', 'reviewKeys', 'quorumAnyAgent', 'usageAgents', 'feedbackCli', 'taskEdit', 'limitPace', 'workspaceCheckout', 'deviceKey', 'crossAgent', 'runProgress', 'systemGpu', 'extensions', 'kittyGraphics', 'visualProof', 'voice', 'acp', 'piMaki']);
    expect(STEPS.find((s) => s.id === 'autoUpdate')?.targets).toContain('updates');
  });

  it('shows the three 0.34 steps to users who saw 0.33', () => {
    expect(stepsFor('whatsNew', '0.33').map((s) => s.id)).toEqual(['autoApprove', 'merged', 'uninstall', 'autoUpdate', 'subjects', 'sourceControl', 'reviewMap', 'lidClosed', 'recordBug', 'quorum', 'installAgent', 'mistralVibe', 'cost', 'taskType', 'agentTasks', 'hosts', 'stickyNotes', 'panelGit', 'reviewKeys', 'quorumAnyAgent', 'usageAgents', 'feedbackCli', 'taskEdit', 'limitPace', 'workspaceCheckout', 'deviceKey', 'crossAgent', 'runProgress', 'systemGpu', 'extensions', 'kittyGraphics', 'visualProof', 'voice', 'acp', 'piMaki']);
    const step = STEPS.find((s) => s.id === 'autoApprove')!;
    expect(targetOf(step, (n) => n === 'auto-approve' || n === 'settings')).toBe('auto-approve');
    expect(targetOf(step, (n) => n === 'settings' || n === 'palette')).toBe('settings');
    expect(targetOf(step, (n) => n === 'palette')).toBe('palette');
  });
});

describe('tour versioning', () => {
  const releases: Step[] = [
    ...steps,
    { id: 'chips', targets: ['chips'], since: '0.23' },
    { id: 'kanban', targets: ['kanban'], since: '0.24' },
    { id: 'organize', targets: ['organize'], since: '0.26' },
    { id: 'feedback', targets: ['feedback'], since: '0.30' },
  ];

  it('compares versions by number, not text', () => {
    expect(compareVersions('0.9', '0.10')).toBeLessThan(0);
    expect(compareVersions('1.0', '0.26')).toBeGreaterThan(0);
    expect(compareVersions('0.17', '0.17.0')).toBe(0);
    expect(compareVersions('1', '1.0')).toBe(0);
  });

  it('shows the full tour to new users', () => {
    expect(modeFor(undefined, '0.17')).toBe('full');
    expect(modeFor(0, '0.17')).toBe('full');
  });

  it('shows only the steps of the release after the one seen', () => {
    expect(modeFor('0.15', '0.17')).toBe('whatsNew');
    expect(stepsFor('whatsNew', '0.15', steps).map((s) => s.id)).toEqual(['review']);
    expect(stepsFor('full', '0.15', steps)).toHaveLength(steps.length);
  });

  it('shows every release missed since the one seen, oldest first', () => {
    expect(modeFor('0.22', '0.26')).toBe('whatsNew');
    expect(stepsFor('whatsNew', '0.22', releases).map((s) => s.id)).toEqual(['chips', 'kanban', 'organize', 'feedback']);
    expect(stepsFor('whatsNew', '0.24', releases).map((s) => s.id)).toEqual(['organize', 'feedback']);
  });

  it('orders missed steps by release, whatever their order in the list', () => {
    expect(stepsFor('whatsNew', '0.15', [...releases].reverse()).map((s) => s.since)).toEqual(['0.17', '0.23', '0.24', '0.26', '0.30']);
  });

  it('maps the old numeric tour versions to their releases', () => {
    expect(seenVersion(1)).toBe('0.15');
    expect(seenVersion(2)).toBe('0.17');
    expect(seenVersion(7)).toBe('0.17');
    expect(seenVersion(0)).toBeUndefined();
    expect(seenVersion(undefined)).toBeUndefined();
    expect(stepsFor('whatsNew', 1, releases).map((s) => s.id)).toEqual(['review', 'chips', 'kanban', 'organize', 'feedback']);
    expect(stepsFor('whatsNew', 2, releases).map((s) => s.id)).toEqual(['chips', 'kanban', 'organize', 'feedback']);
  });

  it('shows the organize step to users who saw the 0.15 tour', () => {
    expect(modeFor(1)).toBe('whatsNew');
    expect(stepsFor('whatsNew', 1).map((s) => s.id)).toEqual(['organize', 'settings', 'paletteKey', 'demo', 'gpuTerminal', 'worktreeCleanup', 'switchboard', 'clickCursor', 'palettes', 'skills', 'autoApprove', 'merged', 'uninstall', 'autoUpdate', 'subjects', 'sourceControl', 'reviewMap', 'lidClosed', 'recordBug', 'quorum', 'installAgent', 'mistralVibe', 'cost', 'taskType', 'agentTasks', 'hosts', 'stickyNotes', 'panelGit', 'reviewKeys', 'quorumAnyAgent', 'usageAgents', 'feedbackCli', 'taskEdit', 'limitPace', 'workspaceCheckout', 'deviceKey', 'crossAgent', 'runProgress', 'systemGpu', 'extensions', 'kittyGraphics', 'visualProof', 'voice', 'acp', 'piMaki']);
    expect(stepsFor('full', undefined).map((s) => s.id)).toContain('organize');
    expect(targetOf(STEPS.find((s) => s.id === 'organize')!, (n) => n === 'workspaces')).toBe('workspaces');
  });

  it('shows the 0.25 to 0.29 steps to users who saw 0.24', () => {
    expect(modeFor('0.24')).toBe('whatsNew');
    expect(stepsFor('whatsNew', '0.24').map((s) => s.id)).toEqual(['settings', 'paletteKey', 'demo', 'gpuTerminal', 'worktreeCleanup', 'switchboard', 'clickCursor', 'palettes', 'skills', 'autoApprove', 'merged', 'uninstall', 'autoUpdate', 'subjects', 'sourceControl', 'reviewMap', 'lidClosed', 'recordBug', 'quorum', 'installAgent', 'mistralVibe', 'cost', 'taskType', 'agentTasks', 'hosts', 'stickyNotes', 'panelGit', 'reviewKeys', 'quorumAnyAgent', 'usageAgents', 'feedbackCli', 'taskEdit', 'limitPace', 'workspaceCheckout', 'deviceKey', 'crossAgent', 'runProgress', 'systemGpu', 'extensions', 'kittyGraphics', 'visualProof', 'voice', 'acp', 'piMaki']);
    expect(stepsFor('full', undefined).map((s) => s.id)).toContain('settings');
    expect(targetOf(STEPS.find((s) => s.id === 'settings')!, (n) => n === 'settings')).toBe('settings');
  });

  it('shows the GPU rendering, worktree cleanup and Switchboard steps to users who saw 0.27', () => {
    expect(modeFor('0.27')).toBe('whatsNew');
    expect(stepsFor('whatsNew', '0.27').map((s) => s.id)).toEqual(['gpuTerminal', 'worktreeCleanup', 'switchboard', 'clickCursor', 'palettes', 'skills', 'autoApprove', 'merged', 'uninstall', 'autoUpdate', 'subjects', 'sourceControl', 'reviewMap', 'lidClosed', 'recordBug', 'quorum', 'installAgent', 'mistralVibe', 'cost', 'taskType', 'agentTasks', 'hosts', 'stickyNotes', 'panelGit', 'reviewKeys', 'quorumAnyAgent', 'usageAgents', 'feedbackCli', 'taskEdit', 'limitPace', 'workspaceCheckout', 'deviceKey', 'crossAgent', 'runProgress', 'systemGpu', 'extensions', 'kittyGraphics', 'visualProof', 'voice', 'acp', 'piMaki']);
  });

  it('points the demo step at the Demo mode pill in the demo, else at the host chip', () => {
    const demo = STEPS.find((s) => s.id === 'demo')!;
    expect(targetOf(demo, (n) => n === 'demo' || n === 'host')).toBe('demo');
    expect(targetOf(demo, (n) => n === 'host')).toBe('host');
  });

  it('points the settings step at the More tab on a phone', () => {
    expect(targetOf(STEPS.find((s) => s.id === 'settings')!, (n) => n === 'palette')).toBe('palette');
  });

  it('shows the steps added after 0.17 to users who saw the 0.17 tour', () => {
    expect(modeFor('0.17')).toBe('whatsNew');
    expect(stepsFor('whatsNew', '0.17').map((s) => s.id)).toEqual(['settings', 'paletteKey', 'demo', 'gpuTerminal', 'worktreeCleanup', 'switchboard', 'clickCursor', 'palettes', 'skills', 'autoApprove', 'merged', 'uninstall', 'autoUpdate', 'subjects', 'sourceControl', 'reviewMap', 'lidClosed', 'recordBug', 'quorum', 'installAgent', 'mistralVibe', 'cost', 'taskType', 'agentTasks', 'hosts', 'stickyNotes', 'panelGit', 'reviewKeys', 'quorumAnyAgent', 'usageAgents', 'feedbackCli', 'taskEdit', 'limitPace', 'workspaceCheckout', 'deviceKey', 'crossAgent', 'runProgress', 'systemGpu', 'extensions', 'kittyGraphics', 'visualProof', 'voice', 'acp', 'piMaki']);
    expect(STEPS.find((s) => s.id === 'paletteKey')?.since).toBe('0.25');
  });

  it('shows the 0.27, 0.28 and 0.29 steps to users who saw 0.26', () => {
    expect(modeFor('0.26')).toBe('whatsNew');
    expect(stepsFor('whatsNew', '0.26').map((s) => s.id)).toEqual(['demo', 'gpuTerminal', 'worktreeCleanup', 'switchboard', 'clickCursor', 'palettes', 'skills', 'autoApprove', 'merged', 'uninstall', 'autoUpdate', 'subjects', 'sourceControl', 'reviewMap', 'lidClosed', 'recordBug', 'quorum', 'installAgent', 'mistralVibe', 'cost', 'taskType', 'agentTasks', 'hosts', 'stickyNotes', 'panelGit', 'reviewKeys', 'quorumAnyAgent', 'usageAgents', 'feedbackCli', 'taskEdit', 'limitPace', 'workspaceCheckout', 'deviceKey', 'crossAgent', 'runProgress', 'systemGpu', 'extensions', 'kittyGraphics', 'visualProof', 'voice', 'acp', 'piMaki']);
    expect(STEPS.find((s) => s.id === 'gpuTerminal')?.since).toBe('0.28');
  });

  it('shows the worktree cleanup and Switchboard steps to users who saw 0.28', () => {
    expect(TOUR_VERSION).toBe('0.41');
    expect(modeFor('0.28')).toBe('whatsNew');
    expect(stepsFor('whatsNew', '0.28').map((s) => s.id)).toEqual(['worktreeCleanup', 'switchboard', 'clickCursor', 'palettes', 'skills', 'autoApprove', 'merged', 'uninstall', 'autoUpdate', 'subjects', 'sourceControl', 'reviewMap', 'lidClosed', 'recordBug', 'quorum', 'installAgent', 'mistralVibe', 'cost', 'taskType', 'agentTasks', 'hosts', 'stickyNotes', 'panelGit', 'reviewKeys', 'quorumAnyAgent', 'usageAgents', 'feedbackCli', 'taskEdit', 'limitPace', 'workspaceCheckout', 'deviceKey', 'crossAgent', 'runProgress', 'systemGpu', 'extensions', 'kittyGraphics', 'visualProof', 'voice', 'acp', 'piMaki']);
    expect(targetOf(STEPS.find((s) => s.id === 'switchboard')!, (n) => n === 'switchboard')).toBe('switchboard');
    expect(modeFor('0.33')).toBe('whatsNew');
    expect(targetOf(STEPS.find((s) => s.id === 'worktreeCleanup')!, (n) => n === 'palette')).toBe('palette');
  });

  it('shows the palettes step to users who saw 0.29 or 0.30', () => {
    expect(stepsFor('whatsNew', '0.29').map((s) => s.id)).toEqual(['clickCursor', 'palettes', 'skills', 'autoApprove', 'merged', 'uninstall', 'autoUpdate', 'subjects', 'sourceControl', 'reviewMap', 'lidClosed', 'recordBug', 'quorum', 'installAgent', 'mistralVibe', 'cost', 'taskType', 'agentTasks', 'hosts', 'stickyNotes', 'panelGit', 'reviewKeys', 'quorumAnyAgent', 'usageAgents', 'feedbackCli', 'taskEdit', 'limitPace', 'workspaceCheckout', 'deviceKey', 'crossAgent', 'runProgress', 'systemGpu', 'extensions', 'kittyGraphics', 'visualProof', 'voice', 'acp', 'piMaki']);
    expect(modeFor('0.30')).toBe('whatsNew');
    expect(stepsFor('whatsNew', '0.30').map((s) => s.id)).toEqual(['palettes', 'skills', 'autoApprove', 'merged', 'uninstall', 'autoUpdate', 'subjects', 'sourceControl', 'reviewMap', 'lidClosed', 'recordBug', 'quorum', 'installAgent', 'mistralVibe', 'cost', 'taskType', 'agentTasks', 'hosts', 'stickyNotes', 'panelGit', 'reviewKeys', 'quorumAnyAgent', 'usageAgents', 'feedbackCli', 'taskEdit', 'limitPace', 'workspaceCheckout', 'deviceKey', 'crossAgent', 'runProgress', 'systemGpu', 'extensions', 'kittyGraphics', 'visualProof', 'voice', 'acp', 'piMaki']);
    const step = STEPS.find((s) => s.id === 'palettes')!;
    expect(step.since).toBe('0.31');
    expect(targetOf(step, (n) => n === 'settings')).toBe('settings');
    expect(targetOf(step, (n) => n === 'palette')).toBe('palette');
  });

  it('shows the click-to-move-cursor step to users who saw 0.29', () => {
    expect(modeFor('0.29')).toBe('whatsNew');
    expect(stepsFor('whatsNew', '0.29').map((s) => s.id)).toEqual(['clickCursor', 'palettes', 'skills', 'autoApprove', 'merged', 'uninstall', 'autoUpdate', 'subjects', 'sourceControl', 'reviewMap', 'lidClosed', 'recordBug', 'quorum', 'installAgent', 'mistralVibe', 'cost', 'taskType', 'agentTasks', 'hosts', 'stickyNotes', 'panelGit', 'reviewKeys', 'quorumAnyAgent', 'usageAgents', 'feedbackCli', 'taskEdit', 'limitPace', 'workspaceCheckout', 'deviceKey', 'crossAgent', 'runProgress', 'systemGpu', 'extensions', 'kittyGraphics', 'visualProof', 'voice', 'acp', 'piMaki']);
    expect(targetOf(STEPS.find((s) => s.id === 'clickCursor')!, (n) => n === 'tabs')).toBe('tabs');
  });

  it('points the GPU rendering step at settings, or the More tab on a phone', () => {
    const step = STEPS.find((s) => s.id === 'gpuTerminal')!;
    expect(targetOf(step, (n) => n === 'settings')).toBe('settings');
    expect(targetOf(step, (n) => n === 'palette')).toBe('palette');
  });

  it('points the Switchboard step at its Settings button, else Settings or the palette', () => {
    const step = STEPS.find((s) => s.id === 'switchboard')!;
    expect(step.since).toBe('0.29');
    expect(targetOf(step, (n) => n === 'switchboard' || n === 'settings')).toBe('switchboard');
    expect(targetOf(step, (n) => n === 'settings')).toBe('settings');
    expect(targetOf(step, (n) => n === 'palette')).toBe('palette');
  });

  it('shows skills and auto-approval to users who saw 0.31 or 0.32', () => {
    expect(modeFor('0.31')).toBe('whatsNew');
    expect(stepsFor('whatsNew', '0.31').map((s) => s.id)).toEqual(['skills', 'autoApprove', 'merged', 'uninstall', 'autoUpdate', 'subjects', 'sourceControl', 'reviewMap', 'lidClosed', 'recordBug', 'quorum', 'installAgent', 'mistralVibe', 'cost', 'taskType', 'agentTasks', 'hosts', 'stickyNotes', 'panelGit', 'reviewKeys', 'quorumAnyAgent', 'usageAgents', 'feedbackCli', 'taskEdit', 'limitPace', 'workspaceCheckout', 'deviceKey', 'crossAgent', 'runProgress', 'systemGpu', 'extensions', 'kittyGraphics', 'visualProof', 'voice', 'acp', 'piMaki']);
    expect(stepsFor('whatsNew', '0.32').map((s) => s.id)).toEqual(['skills', 'autoApprove', 'merged', 'uninstall', 'autoUpdate', 'subjects', 'sourceControl', 'reviewMap', 'lidClosed', 'recordBug', 'quorum', 'installAgent', 'mistralVibe', 'cost', 'taskType', 'agentTasks', 'hosts', 'stickyNotes', 'panelGit', 'reviewKeys', 'quorumAnyAgent', 'usageAgents', 'feedbackCli', 'taskEdit', 'limitPace', 'workspaceCheckout', 'deviceKey', 'crossAgent', 'runProgress', 'systemGpu', 'extensions', 'kittyGraphics', 'visualProof', 'voice', 'acp', 'piMaki']);
    const step = STEPS.find((s) => s.id === 'skills')!;
    expect(step.since).toBe('0.33');
    expect(targetOf(step, (n) => n === 'settings')).toBe('settings');
  });

  it('shows the Merged column step to users who saw 0.33', () => {
    expect(modeFor('0.33')).toBe('whatsNew');
    expect(stepsFor('whatsNew', '0.33').map((s) => s.id)).toEqual(['autoApprove', 'merged', 'uninstall', 'autoUpdate', 'subjects', 'sourceControl', 'reviewMap', 'lidClosed', 'recordBug', 'quorum', 'installAgent', 'mistralVibe', 'cost', 'taskType', 'agentTasks', 'hosts', 'stickyNotes', 'panelGit', 'reviewKeys', 'quorumAnyAgent', 'usageAgents', 'feedbackCli', 'taskEdit', 'limitPace', 'workspaceCheckout', 'deviceKey', 'crossAgent', 'runProgress', 'systemGpu', 'extensions', 'kittyGraphics', 'visualProof', 'voice', 'acp', 'piMaki']);
    const step = STEPS.find((s) => s.id === 'merged')!;
    expect(step.since).toBe('0.34');
    expect(targetOf(step, (n) => n === 'merged' || n === 'kanban')).toBe('merged');
    expect(targetOf(step, (n) => n === 'kanban')).toBe('kanban');
  });

  it('shows nothing once the current release was seen', () => {
    expect(modeFor('0.25', '0.25')).toBeNull();
    expect(modeFor('0.26', '0.25')).toBeNull();
    expect(modeFor('0.33')).toBe('whatsNew');
    expect(modeFor('0.34')).toBe('whatsNew');
    expect(modeFor('0.35')).toBe('whatsNew');
    expect(modeFor('0.36')).toBe('whatsNew');
    expect(modeFor('0.37')).toBe('whatsNew');
    expect(modeFor('0.38')).toBe('whatsNew');
    expect(modeFor(2, '0.17')).toBeNull();
  });
});

describe('tour keys', () => {
  it('maps arrows and escape', () => {
    expect(keyAction('ArrowRight')).toBe('next');
    expect(keyAction('ArrowLeft')).toBe('back');
    expect(keyAction('Escape')).toBe('close');
    expect(keyAction('Enter')).toBeNull();
    expect(keyAction('a')).toBeNull();
  });
});

describe('0.36 tour', () => {
  it('shows the shared-window step, then sticky notes, last of 0.36, to a user coming from 0.35', () => {
    expect(stepsFor('whatsNew', '0.35').map((s) => s.id).slice(-18, -3)).toEqual(['panelGit', 'reviewKeys', 'quorumAnyAgent', 'usageAgents', 'feedbackCli', 'taskEdit', 'limitPace', 'workspaceCheckout', 'deviceKey', 'crossAgent', 'runProgress', 'systemGpu', 'extensions', 'kittyGraphics', 'visualProof']);
    const step = STEPS.find((s) => s.id === 'hosts')!;
    expect(targetOf(step, (n) => n === 'host-sections' || n === 'hosts')).toBe('host-sections');
    expect(targetOf(step, (n) => n === 'hosts')).toBe('hosts');
    expect(step.targets).not.toContain('host');
  });
});

describe('0.37 tour', () => {
  it('shows the side panel Git tab, the review map keys and the any-agent quorum to a user coming from 0.36, on the tab or else the panel', () => {
    expect(modeFor('0.36')).toBe('whatsNew');
    expect(stepsFor('whatsNew', '0.36').map((s) => s.id)).toEqual(['panelGit', 'reviewKeys', 'quorumAnyAgent', 'usageAgents', 'feedbackCli', 'taskEdit', 'limitPace', 'workspaceCheckout', 'deviceKey', 'crossAgent', 'runProgress', 'systemGpu', 'extensions', 'kittyGraphics', 'visualProof', 'voice', 'acp', 'piMaki']);
    expect(stepsFor('whatsNew', '0.37').map((s) => s.id)).toEqual(['quorumAnyAgent', 'usageAgents', 'feedbackCli', 'taskEdit', 'limitPace', 'workspaceCheckout', 'deviceKey', 'crossAgent', 'runProgress', 'systemGpu', 'extensions', 'kittyGraphics', 'visualProof', 'voice', 'acp', 'piMaki']);
    const qa = STEPS.find((s) => s.id === 'quorumAnyAgent')!;
    expect(qa.since).toBe('0.38');
    expect(targetOf(qa, (n) => n === 'quorum' || n === 'kanban')).toBe('quorum');
    const step = STEPS.find((s) => s.id === 'panelGit')!;
    expect(targetOf(step, (n) => n === 'panel-git-tab' || n === 'panel')).toBe('panel-git-tab');
    expect(targetOf(step, (n) => n === 'panel')).toBe('panel');
    expect(modeFor('0.37')).toBe('whatsNew');
    expect(modeFor('0.38')).toBe('whatsNew');
  });

  it('points the review map keys at the List | Map switch, else at the Review tab', () => {
    const step = STEPS.find((s) => s.id === 'reviewKeys')!;
    expect(step.since).toBe('0.37');
    expect(targetOf(step, (n) => n === 'review-map' || n === 'review')).toBe('review-map');
    expect(targetOf(step, (n) => n === 'review')).toBe('review');
  });

  it('leaves the review map keys out on a phone, which has no keyboard', () => {
    const step = STEPS.find((s) => s.id === 'reviewKeys')!;
    expect(visibleSteps([step], () => true, true)).toEqual([]);
    expect(visibleSteps([step], () => true, false)).toEqual([step]);
  });
});

describe('0.38 tour', () => {
  it('shows the any-agent quorum, usage agents, choose-the-CLI and task edit steps to a user coming from 0.37, on the Send with… button or else the feedback button', () => {
    expect(modeFor('0.37')).toBe('whatsNew');
    expect(stepsFor('whatsNew', '0.37').map((s) => s.id)).toEqual(['quorumAnyAgent', 'usageAgents', 'feedbackCli', 'taskEdit', 'limitPace', 'workspaceCheckout', 'deviceKey', 'crossAgent', 'runProgress', 'systemGpu', 'extensions', 'kittyGraphics', 'visualProof', 'voice', 'acp', 'piMaki']);
    const step = STEPS.find((s) => s.id === 'feedbackCli')!;
    expect(step.since).toBe('0.38');
    expect(targetOf(step, (n) => n === 'feedback-cli' || n === 'feedback')).toBe('feedback-cli');
    expect(targetOf(step, (n) => n === 'feedback')).toBe('feedback');
    expect(modeFor('0.38')).toBe('whatsNew');
  });

  it('shows the task edit step to a user coming from 0.37, pointing at the Edit button of a task, else at the board', () => {
    const step = STEPS.find((s) => s.id === 'taskEdit')!;
    expect(step.since).toBe('0.38');
    expect(targetOf(step, (n) => n === 'task-edit' || n === 'kanban')).toBe('task-edit');
    expect(targetOf(step, (n) => n === 'kanban')).toBe('kanban');
  });

  it('shows the plan limit pace step to users who saw 0.37, on the side panel limit rows else on the panel', () => {
    const step = STEPS.find((s) => s.id === 'limitPace')!;
    expect(step.since).toBe('0.38');
    expect(targetOf(step, (n) => n === 'plan-limits' || n === 'panel')).toBe('plan-limits');
    expect(targetOf(step, (n) => n === 'panel')).toBe('panel');
  });

  it('shows the usage agents step to users who saw 0.37, on the usage agents dropdown else on the usage chip', () => {
    const step = STEPS.find((s) => s.id === 'usageAgents')!;
    expect(step.since).toBe('0.38');
    expect(targetOf(step, (n) => n === 'usage-agents' || n === 'chips')).toBe('usage-agents');
    expect(targetOf(step, (n) => n === 'chips')).toBe('chips');
  });
});

describe('0.39 tour', () => {
  it('shows the per-workspace checkout step to a desktop user coming from 0.38, on the tab bar + else on the tabs', () => {
    expect(modeFor('0.38')).toBe('whatsNew');
    expect(stepsFor('whatsNew', '0.38').map((s) => s.id)).toEqual(['workspaceCheckout', 'deviceKey', 'crossAgent', 'runProgress', 'systemGpu', 'extensions', 'kittyGraphics', 'visualProof', 'voice', 'acp', 'piMaki']);
    const step = STEPS.find((s) => s.id === 'workspaceCheckout')!;
    expect(step.desktopOnly).toBe(true);
    expect(targetOf(step, (n) => n === 'new-tab' || n === 'tabs')).toBe('new-tab');
    expect(targetOf(step, (n) => n === 'tabs')).toBe('tabs');
    expect(visibleSteps([step], () => true, true)).toEqual([]);
    expect(modeFor('0.39')).toBe('whatsNew');
  });
});

describe('0.41 tour', () => {
  it('shows the run progress step to a user coming from 0.40, on the strip above the composer', () => {
    expect(modeFor('0.40')).toBe('whatsNew');
    expect(stepsFor('whatsNew', '0.40').map((s) => s.id)).toEqual(['crossAgent', 'runProgress', 'systemGpu', 'extensions', 'kittyGraphics', 'visualProof', 'voice', 'acp', 'piMaki']);
    const step = STEPS.find((s) => s.id === 'runProgress')!;
    expect(step.since).toBe('0.41');
    expect(targetOf(step, (n) => n === 'run-progress')).toBe('run-progress');
    expect(targetOf(step, (n) => n === 'view')).toBe('view');
    expect(modeFor('0.41')).toBeNull();
  });

  it('shows the terminal images step, pointing at Settings or the palette', () => {
    const step = STEPS.find((s) => s.id === 'kittyGraphics')!;
    expect(step.since).toBe('0.41');
    expect(targetOf(step, (n) => n === 'settings')).toBe('settings');
    expect(targetOf(step, (n) => n === 'palette')).toBe('palette');
  });
});

describe('0.40 tour', () => {
  it('shows the device key step only on a phone, to a user coming from 0.39, on the host chip', () => {
    expect(modeFor('0.39')).toBe('whatsNew');
    expect(stepsFor('whatsNew', '0.39').map((s) => s.id)).toEqual(['deviceKey', 'crossAgent', 'runProgress', 'systemGpu', 'extensions', 'kittyGraphics', 'visualProof', 'voice', 'acp', 'piMaki']);
    const step = STEPS.find((s) => s.id === 'deviceKey')!;
    expect(step.since).toBe('0.40');
    expect(step.phoneOnly).toBe(true);
    expect(targetOf(step, (n) => n === 'host')).toBe('host');
    expect(visibleSteps([step], () => true, true)).toEqual([step]);
    expect(visibleSteps([step], () => true, false)).toEqual([]);
    expect(visibleSteps([step], () => false, true)).toEqual([]);
    expect(modeFor('0.40')).toBe('whatsNew');
  });
});

describe('GPU metrics tour step', () => {
  it('points the GPU metrics step at the metrics dropdown, else at the system chip', () => {
    const step = STEPS.find((s) => s.id === 'systemGpu')!;
    expect(step.since).toBe('0.41');
    expect(stepsFor('whatsNew', '0.40').map((s) => s.id)).toEqual(['crossAgent', 'runProgress', 'systemGpu', 'extensions', 'kittyGraphics', 'visualProof', 'voice', 'acp', 'piMaki']);
    expect(targetOf(step, (n) => n === 'system-metrics' || n === 'chips')).toBe('system-metrics');
    expect(targetOf(step, (n) => n === 'chips')).toBe('chips');
  });
});

describe('cross-agent tour step', () => {
  it('points the delegation step at the Delegated list, else at the panel', () => {
    const step = STEPS.find((s) => s.id === 'crossAgent')!;
    expect(step.since).toBe('0.41');
    expect(targetOf(step, (n) => n === 'delegations' || n === 'panel')).toBe('delegations');
    expect(targetOf(step, (n) => n === 'panel')).toBe('panel');
  });
});

describe('voice tour step', () => {
  it('ships in 0.41 and shows to a user coming from 0.40', () => {
    const step = STEPS.find((s) => s.id === 'voice')!;
    expect(step.since).toBe('0.41');
    expect(stepsFor('whatsNew', '0.40').map((s) => s.id)).toContain('voice');
  });
});
