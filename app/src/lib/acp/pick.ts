import type { AcpAgent, AcpSession } from './types';

export function sortAgents(list: AcpAgent[]): AcpAgent[] {
  const rank = (a: AcpAgent) => (a.installed ? 0 : a.available ? 1 : 2);
  return list.map((a, i) => ({ a, i })).sort((x, y) => rank(x.a) - rank(y.a) || x.i - y.i).map((x) => x.a);
}

export function filterAgents(list: AcpAgent[], q: string): AcpAgent[] {
  const s = q.trim().toLowerCase();
  const all = sortAgents(list);
  return s ? all.filter((a) => a.name.toLowerCase().includes(s) || a.id.toLowerCase().includes(s)) : all;
}

export interface CwdSources {
  selected?: { lineId?: string | null; termId?: string | null } | null;
  lines: { line: { id: string; worktreePath?: string } }[];
  terms: { id: string; cwd: string }[];
  workspace?: { cwd?: string | null; path: string | null } | null;
  projects: { path: string }[];
}

export function defaultCwd(s: CwdSources): string {
  const sel = s.selected;
  const line = sel?.lineId ? s.lines.find((l) => l.line.id === sel.lineId) : undefined;
  const term = sel?.termId ? s.terms.find((x) => x.id === sel.termId) : undefined;
  return line?.line.worktreePath || term?.cwd || s.workspace?.cwd || s.workspace?.path || s.projects[0]?.path || '';
}

export function sortSessions(list: AcpSession[]): AcpSession[] {
  return list.slice().sort((a, b) => (b.updatedAt ?? 0) - (a.updatedAt ?? 0));
}
