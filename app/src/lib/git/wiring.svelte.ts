import { untrack } from 'svelte';
import { reviewApi } from '../review/api';
import type { Related, ReviewTarget } from '../review/types';
import { app } from '../state.svelte';
import { commitRequest, targetKey, touches, type Scm } from './scm.svelte';
import { gt } from './strings';
import type { ScmSubmodule } from './types';
import { worktreeChoices } from './worktrees';

export class Places {
  related = $state.raw<Related | null>(null);
  subs = $state.raw<Record<string, ScmSubmodule[]>>({});

  constructor(
    private scm: Scm,
    session: () => ReviewTarget | null,
  ) {
    let sent = 0;
    let shown = 0;
    let key = '';
    let from: typeof app.client = null;
    $effect(() => {
      const t = session();
      const client = app.client;
      const here = targetKey(t);
      if (here !== key || client !== from) shown = sent;
      key = here;
      from = client;
      if (!t || !client) {
        this.related = null;
        return;
      }
      const n = ++sent;
      untrack(() => {
        reviewApi(client)
          .related(t)
          .catch(() => null)
          .then((r) => {
            if (n <= shown) return;
            shown = n;
            this.related = r;
          });
      });
    });
    $effect(() => {
      const st = scm.status;
      if (!st?.submodules?.length || this.subs[st.worktree]) return;
      untrack(() => (this.subs = { ...this.subs, [st.worktree]: st.submodules }));
    });
  }

  get choices() {
    return worktreeChoices(this.related, this.subs, this.scm.status?.worktree);
  }
}

export function reloadOnChange(scm: Scm): () => void {
  let timer: ReturnType<typeof setTimeout> | undefined;
  const off = app.onChange((_p, _n, e) => {
    if (!touches(scm.status, e)) return;
    clearTimeout(timer);
    timer = setTimeout(() => scm.load(), 300);
  });
  return () => {
    off();
    clearTimeout(timer);
  };
}

export interface Message {
  get: () => string;
  set: (text: string) => void;
}

export async function commitChanges(scm: Scm, message: Message, o: { push?: boolean; amend?: boolean; all?: boolean }) {
  if (!scm.status) return;
  const sent = message.get();
  const r = await scm.commit(commitRequest(scm.status, sent, o));
  if (!r) return;
  if (message.get() === sent) message.set('');
  app.notify(gt('sc.committed', { sha: (r.commit ?? '').slice(0, 7) }));
}
