import { findAgent, pickAgent, DEFAULT_PTY } from '../agents';
import { app } from '../state.svelte';
import { settings } from '../settings/settings.svelte';
import { newTabKey } from '../tabs/tabs';
import { reviewKey } from '../review/keys';
import { saveBase } from '../review/base';
import { ui, isPhone } from '../mobile/ui.svelte';
import { focusPane, openInFocused, split, update, type Layout } from '../workspace/workspace.svelte';
import { gt } from './strings';
import { githubApi } from './api';
import { askConfig, asked, idOf, type Asked } from './ask.svelte';
import type { ReviewRequest, StartedReview } from './types';
import { DaemonError } from '../daemon/client';
import type { Term } from '../types';
import { hostKey } from '../window';
import { termKey } from '../session/keys';
import { launchDefaults } from '../settings/launch';

export const PR_REVIEWS_KEY = newTabKey('prs', 'github');

export function openPrReviews() {
  app.open(null);
  app.view = 'agents';
  if (isPhone()) ui.tab = 'agents';
  update((l) => openInFocused(l, PR_REVIEWS_KEY));
  app.selectedKey = PR_REVIEWS_KEY;
}

export function beside(l: Layout, review: string, term: string, phone: boolean): Layout {
  const withReview = openInFocused(l, review);
  if (phone) return openInFocused(withReview, term);
  const next = withReview.panes.length < 2 ? split(withReview, 'horizontal') : focusPane(withReview, withReview.focused === 0 ? 1 : 0);
  return openInFocused(next, term);
}

function show(term: Term, worktree: string, base: string) {
  saveBase(worktree, `origin/${base}`);
  if (!app.data.terms.some((t) => t.id === term.id)) app.data = { ...app.data, terms: [...app.data.terms, term] };
  const key = termKey(term.id);
  app.view = 'agents';
  update((l) => beside(l, reviewKey({ worktree }), key, isPhone()));
  app.selectedKey = key;
}

export function newTerm(terms: Term[], title: string, known: Set<string>): Term | undefined {
  return terms.find((x) => x.title === title && !known.has(x.id));
}

export function waitStep(from: string, host: string, terms: Term[], title: string, known: Set<string>): Term | 'abort' | null {
  if (host !== from) return 'abort';
  return newTerm(terms, title, known) ?? null;
}

export function whenTerm(title: string, known: Set<string>, then: (t: Term) => void, limitMs = 15 * 60_000) {
  let timer: ReturnType<typeof setTimeout> | undefined;
  let done = false;
  const from = hostKey(app.conn.target);
  const stop = $effect.root(() => {
    $effect(() => {
      const step = waitStep(from, hostKey(app.conn.target), app.data.terms, title, known);
      if (!step || done) return;
      done = true;
      queueMicrotask(() => {
        stop();
        clearTimeout(timer);
        if (step !== 'abort') then(step);
      });
    });
  });
  timer = setTimeout(stop, limitMs);
  return stop;
}

export async function startReview(pr: ReviewRequest, opts: { autoApprove?: boolean; acceptConfig?: string } = {}): Promise<StartedReview | null> {
  const client = app.requireClient();
  const agentId = pickAgent(app.agents, settings.defaultAgent);
  const agent = findAgent(app.agents, agentId);
  const [owner, name] = pr.repo.split('/');
  const known = new Set(app.data.terms.map((t) => t.id));
  const here = app.here();
  const host = hostKey(app.conn.target);
  const id = idOf(pr.repo, pr.number, host);
  const mine: Asked = { pr, autoApprove: !!opts.autoApprove, host };
  asked.set(id, mine);
  const res = await githubApi(client)
    .startReview(owner, name, pr.number, {
      ...launchDefaults(agentId, app.agents),
      ...DEFAULT_PTY,
      ...opts,
      baseRefName: pr.baseRefName,
    })
    .catch((e) => {
      if (!(e instanceof DaemonError) || !e.status) throw e;
      if (askConfig({ ...(e.body as object | undefined), repo: pr.repo, number: pr.number }, host)) return null;
      asked.delete(id);
      throw e;
    });
  if (!res) return null;
  const started = gt('started', { agent: agent?.name ?? agentId, n: pr.number });
  if (!here()) {
    if (!('pending' in res)) asked.delete(id);
    return null;
  }
  if ('pending' in res) {
    app.notify(gt('preparing', { n: pr.number }));
    mine.stop = whenTerm(res.title, known, (t) => {
      asked.delete(id);
      show(t, t.cwd, pr.baseRefName);
      app.notify(started);
    });
    return null;
  }
  asked.delete(id);
  show(res.term, res.worktree, pr.baseRefName);
  app.notify(started);
  return res;
}
