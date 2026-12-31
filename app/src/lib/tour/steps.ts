import { compareVersions, seenVersion, type Mode } from './version';

export { compareVersions, modeFor, seenVersion, TOUR_VERSION, type Mode } from './version';

export type StepId = 'host' | 'workspaces' | 'tabs' | 'view' | 'panel' | 'kanban' | 'review' | 'chips' | 'notify' | 'profiles' | 'palette' | 'paletteKey' | 'organize' | 'settings' | 'feedback' | 'demo' | 'gpuTerminal' | 'worktreeCleanup' | 'switchboard' | 'clickCursor' | 'palettes' | 'skills' | 'autoApprove' | 'merged' | 'uninstall' | 'autoUpdate' | 'subjects' | 'sourceControl' | 'reviewMap' | 'lidClosed' | 'recordBug' | 'quorum' | 'installAgent' | 'mistralVibe' | 'piMaki' | 'cost' | 'taskType' | 'agentTasks' | 'hosts' | 'stickyNotes' | 'panelGit' | 'reviewKeys' | 'quorumAnyAgent' | 'usageAgents' | 'feedbackCli' | 'taskEdit' | 'limitPace' | 'workspaceCheckout' | 'deviceKey' | 'crossAgent' | 'runProgress' | 'systemGpu' | 'extensions' | 'kittyGraphics' | 'visualProof' | 'voice' | 'acp';

export interface Step {
  id: StepId;
  targets: string[];
  since: string;
  center?: boolean;
  desktopOnly?: boolean;
  phoneOnly?: boolean;
}

export const STEPS: Step[] = [
  { id: 'host', targets: ['host'], since: '0.15' },
  { id: 'demo', targets: ['demo', 'host'], since: '0.27' },
  { id: 'workspaces', targets: ['workspaces'], since: '0.15' },
  { id: 'tabs', targets: ['tabs'], since: '0.15' },
  { id: 'view', targets: ['view-toggle'], since: '0.15' },
  { id: 'panel', targets: ['panel'], since: '0.15' },
  { id: 'kanban', targets: ['kanban'], since: '0.15' },
  { id: 'review', targets: ['review'], since: '0.15' },
  { id: 'chips', targets: ['chips'], since: '0.15' },
  { id: 'notify', targets: ['hooks', 'settings'], since: '0.15' },
  { id: 'profiles', targets: ['settings'], since: '0.15' },
  { id: 'palette', targets: ['palette'], since: '0.15', center: true },
  { id: 'organize', targets: ['organize', 'workspaces'], since: '0.17' },
  { id: 'settings', targets: ['settings', 'palette'], since: '0.25' },
  { id: 'feedback', targets: ['feedback'], since: '0.15' },
  { id: 'paletteKey', targets: ['palette'], since: '0.25', center: true, desktopOnly: true },
  { id: 'gpuTerminal', targets: ['settings', 'palette'], since: '0.28' },
  { id: 'worktreeCleanup', targets: ['palette'], since: '0.29', center: true },
  { id: 'switchboard', targets: ['switchboard', 'settings', 'palette'], since: '0.29' },
  { id: 'clickCursor', targets: ['tabs'], since: '0.30' },
  { id: 'palettes', targets: ['settings', 'palette'], since: '0.31' },
  { id: 'skills', targets: ['settings'], since: '0.33' },
  { id: 'autoApprove', targets: ['auto-approve', 'settings', 'palette'], since: '0.34' },
  { id: 'merged', targets: ['merged', 'kanban'], since: '0.34' },
  { id: 'uninstall', targets: ['uninstall', 'settings'], since: '0.34' },
  { id: 'autoUpdate', targets: ['updates', 'settings'], since: '0.35' },
  { id: 'subjects', targets: ['subjects', 'workspaces'], since: '0.36' },
  { id: 'sourceControl', targets: ['git-button', 'palette'], since: '0.36' },
  { id: 'reviewMap', targets: ['review-map', 'review', 'palette', 'workspaces'], since: '0.36' },
  { id: 'lidClosed', targets: ['lid-closed', 'settings'], since: '0.36' },
  { id: 'recordBug', targets: ['palette'], since: '0.36', center: true },
  { id: 'quorum', targets: ['quorum', 'kanban'], since: '0.36' },
  { id: 'installAgent', targets: ['new-session', 'palette'], since: '0.36' },
  { id: 'mistralVibe', targets: ['new-session', 'palette'], since: '0.36' },
  { id: 'cost', targets: ['session-cost', 'panel'], since: '0.36' },
  { id: 'taskType', targets: ['task-type', 'kanban'], since: '0.36' },
  { id: 'agentTasks', targets: ['agent-tasks', 'settings'], since: '0.36' },
  { id: 'hosts', targets: ['host-sections', 'hosts'], since: '0.36' },
  { id: 'stickyNotes', targets: ['session-notes', 'workspaces'], since: '0.36' },
  { id: 'panelGit', targets: ['panel-git-tab', 'panel'], since: '0.37' },
  { id: 'reviewKeys', targets: ['review-map', 'review', 'palette', 'workspaces'], since: '0.37', desktopOnly: true },
  { id: 'quorumAnyAgent', targets: ['quorum', 'kanban'], since: '0.38' },
  { id: 'usageAgents', targets: ['usage-agents', 'chips'], since: '0.38' },
  { id: 'feedbackCli', targets: ['feedback-cli', 'feedback'], since: '0.38' },
  { id: 'taskEdit', targets: ['task-edit', 'kanban'], since: '0.38' },
  { id: 'limitPace', targets: ['plan-limits', 'panel'], since: '0.38' },
  { id: 'workspaceCheckout', targets: ['new-tab', 'tabs'], since: '0.39', desktopOnly: true },
  { id: 'deviceKey', targets: ['host'], since: '0.40', phoneOnly: true },
  { id: 'crossAgent', targets: ['delegations', 'panel'], since: '0.41' },
  { id: 'runProgress', targets: ['run-progress', 'view'], since: '0.41' },
  { id: 'systemGpu', targets: ['system-metrics', 'chips'], since: '0.41' },
  { id: 'extensions', targets: ['palette'], since: '0.41', center: true },
  { id: 'kittyGraphics', targets: ['settings', 'palette'], since: '0.41' },
  { id: 'visualProof', targets: ['visual-proof', 'kanban'], since: '0.41' },
  { id: 'voice', targets: ['palette', 'settings'], since: '0.41' },
  { id: 'acp', targets: ['palette'], since: '0.41', center: true },
  { id: 'piMaki', targets: ['new-session', 'palette'], since: '0.41' },
];

export function stepsFor(mode: Mode, seen: number | string | undefined, steps: Step[] = STEPS): Step[] {
  if (mode === 'full') return steps;
  const s = seenVersion(seen) ?? '0';
  return steps.filter((x) => compareVersions(x.since, s) > 0).sort((a, b) => compareVersions(a.since, b.since));
}

export function targetOf(step: Step, has: (name: string) => boolean): string | null {
  return step.targets.find(has) ?? null;
}

export function visibleSteps(steps: Step[], has: (name: string) => boolean, phone = false): Step[] {
  return steps.filter((s) => !(phone && s.desktopOnly) && !(!phone && s.phoneOnly) && (s.center || targetOf(s, has) !== null));
}

export type KeyAction = 'next' | 'back' | 'close';

export function keyAction(key: string): KeyAction | null {
  if (key === 'ArrowRight') return 'next';
  if (key === 'ArrowLeft') return 'back';
  if (key === 'Escape') return 'close';
  return null;
}
