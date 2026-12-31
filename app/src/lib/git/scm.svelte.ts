import type { DaemonEvent } from '../types';
import type { GitApi } from './api';
import type { CommitOptions, ScmResult, ScmStatus, ScmTarget } from './types';
import { errorText } from '../error-text';

export type ScmAction = 'stage' | 'unstage' | 'discard' | 'commit' | 'fetch' | 'pull' | 'push' | 'switch' | 'merge' | 'stash' | 'pop' | 'revert';

export function targetKey(t: ScmTarget | null | undefined): string {
  return t?.worktree ? `w:${t.worktree}` : t?.lineId ? `l:${t.lineId}` : '';
}

export function touches(s: ScmStatus | null, e: DaemonEvent): boolean {
  if (!s) return false;
  if (e.type === 'review.changed') return e.data?.worktree === s.worktree;
  if (e.type === 'git.changed' || e.type === 'worktree.updated') return !e.data?.project || e.data.project === s.project;
  return false;
}

export function fileCount(s: ScmStatus | null): number {
  return s ? s.staged.length + s.changes.length + s.conflicts.length : 0;
}

export function commitRequest(s: ScmStatus, message: string, o: { push?: boolean; amend?: boolean; all?: boolean } = {}): CommitOptions {
  const all = o.all || !s.staged.length;
  return { message: message.trim(), amend: o.amend, push: o.push, all: all || undefined };
}

export const showsBranch = (branch: string | null | undefined, folderName: string): boolean => !branch || branch.replaceAll('/', '-') !== folderName;

export class Scm {
  status = $state.raw<ScmStatus | null>(null);
  error = $state<string | null>(null);
  busy = $state<ScmAction | null>(null);
  loading = $state(false);
  private key = '';
  private seq = 0;
  private phase = '';

  constructor(
    private api: () => GitApi | null,
    private notify: (text: string) => void = () => {},
  ) {}

  target: ScmTarget | null = null;

  setTarget(t: ScmTarget | null) {
    const k = targetKey(t);
    if (k === this.key) return;
    this.key = k;
    this.target = t;
    this.status = null;
    this.error = null;
    this.load();
  }

  connection(phase: string) {
    const back = phase === 'connected' && !!this.phase && this.phase !== 'connected';
    this.phase = phase;
    if (back) this.load();
  }

  async load() {
    const api = this.api();
    const t = this.target;
    if (!api || !t || !targetKey(t)) return;
    const n = ++this.seq;
    const key = this.key;
    this.loading = true;
    try {
      const s = await api.status(t);
      if (n !== this.seq || key !== this.key) return;
      this.status = s;
      this.error = null;
    } catch (e) {
      if (n !== this.seq || key !== this.key) return;
      this.error = errorText(e);
    } finally {
      if (n === this.seq) this.loading = false;
    }
  }

  private async run(name: ScmAction, call: (api: GitApi, t: ScmTarget) => Promise<ScmResult>): Promise<ScmResult | null> {
    const api = this.api();
    const t = this.status ? { worktree: this.status.worktree } : this.target;
    if (!api || !t || this.busy) return null;
    const key = this.key;
    this.busy = name;
    try {
      const r = await call(api, t);
      if (key === this.key) {
        this.seq++;
        this.loading = false;
        this.status = r.status;
        this.error = null;
      }
      return r;
    } catch (e) {
      this.notify(errorText(e));
      return null;
    } finally {
      this.busy = null;
    }
  }

  stage = (files: string[] | 'all') => this.run('stage', (a, t) => a.stage(t, files));
  unstage = (files: string[] | 'all') => this.run('unstage', (a, t) => a.unstage(t, files));
  discard = (files: string[] | 'all') => this.run('discard', (a, t) => a.discard(t, files));
  commit = (o: CommitOptions) => this.run('commit', (a, t) => a.commitChanges(t, o));
  fetch = () => this.run('fetch', (a, t) => a.fetch(t));
  pull = () => this.run('pull', (a, t) => a.pull(t));
  push = () => this.run('push', (a, t) => a.push(t));
  switchTo = (branch: string, create = false) => this.run('switch', (a, t) => a.switchBranch(t, branch, create));
  merge = (rev: string) => this.run('merge', (a, t) => a.merge(t, rev));
  stash = () => this.run('stash', (a, t) => a.stash(t, false));
  pop = () => this.run('pop', (a, t) => a.stash(t, true));
  revert = (sha: string) => this.run('revert', (a, t) => a.revert(t, sha));
}

export type Primary = 'commit' | 'merge' | 'publish' | 'pull' | 'push' | 'none';

export function primaryAction(s: ScmStatus | null, message: string): { kind: Primary; n: number | string; enabled: boolean } {
  if (!s) return { kind: 'none', n: 0, enabled: false };
  const msg = !!message.trim();
  if (s.operation || s.conflicts.length) return { kind: 'merge', n: s.conflicts.length, enabled: msg && !s.conflicts.length && s.staged.length > 0 };
  if (s.staged.length) return { kind: 'commit', n: s.staged.length, enabled: msg };
  if (s.changes.length) return { kind: 'commit', n: s.changes.length, enabled: msg };
  if (s.branch && !s.upstream) return { kind: 'publish', n: 0, enabled: true };
  if (s.behind) return { kind: 'pull', n: s.behind, enabled: true };
  if (s.ahead) return { kind: 'push', n: s.ahead, enabled: true };
  if (s.upstream && (s.behind === null || s.ahead === null)) return { kind: s.behind === null ? 'pull' : 'push', n: '?', enabled: true };
  return { kind: 'none', n: 0, enabled: false };
}
