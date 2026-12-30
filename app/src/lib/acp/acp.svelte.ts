import { SvelteMap } from 'svelte/reactivity';
import { DaemonError } from '../daemon/client';
import type { Api } from '../daemon/api';
import { onPresence, presence } from '../presence';
import { EMPTY_VIEW, reduce, type AcpView } from './reduce';
import type { AcpEvent, AcpSession } from './types';

type AcpApi = Pick<Api, 'acpSession' | 'acpEvents' | 'acpPrompt' | 'acpCancel' | 'acpStop' | 'acpResume' | 'acpAuthenticate' | 'acpConfig' | 'acpPermission'>;

export const WAIT_MS = 25_000;
export const PAGE = 500;
export const BACKOFF_MS = [1_000, 2_000, 4_000, 8_000, 15_000, 30_000];
export const MAX_FEEDS = 8;
export const IDLE_RETRY_MS = 400;

export const acpTitles = new SvelteMap<string, string>();

export function titleOf(s: Pick<AcpSession, 'title' | 'name' | 'agent'>): string {
  return s.title?.trim() || s.name || s.agent;
}

const IDLE = new Set(['stopped', 'failed', 'auth_required']);
const META = new Set(['current_mode_update', 'available_commands_update', 'session_info_update']);

export const message = (e: unknown): string => {
  const body = (e as DaemonError | undefined)?.body as { error?: string } | undefined;
  return body?.error ?? String((e as Error)?.message ?? e);
};

export function needsSession(page: { state: string; needsInput: boolean; events: AcpEvent[] }, have: AcpSession | null): boolean {
  if (!have || have.state !== page.state || !!have.needsInput !== page.needsInput) return true;
  return page.events.some((e) => e.t === 'state' || e.t === 'turn_end' || (e.t === 'update' && META.has(String(e.update?.sessionUpdate))));
}

export class AcpFeed {
  session = $state.raw<AcpSession | null>(null);
  view = $state.raw<AcpView>(EMPTY_VIEW);
  loaded = $state(false);
  offline = $state(false);
  failure = $state<string | null>(null);
  gone = $state(false);

  private users = 0;
  private running = false;
  private failures = 0;
  private timer: ReturnType<typeof setTimeout> | undefined;
  private wake_: (() => void) | undefined;
  private refreshing: Promise<void> | null = null;
  private again = false;
  private grace = 0;
  private off: (() => void) | undefined;
  disposed = false;

  constructor(
    readonly id: string,
    private api: () => AcpApi | null,
  ) {}

  attach(): () => void {
    this.users++;
    if (this.users === 1) this.off = onPresence(() => (presence().visible ? this.wake() : this.pause()));
    this.wake();
    let done = false;
    return () => {
      if (done) return;
      done = true;
      this.users--;
      if (this.users === 0) {
        this.off?.();
        this.off = undefined;
        this.pause();
      }
    };
  }

  get attached(): boolean {
    return this.users > 0;
  }

  private wanted(): boolean {
    return !this.disposed && !this.gone && this.users > 0 && presence().visible;
  }

  wake() {
    if (this.wake_) return void this.wake_();
    if (this.running || !this.wanted()) return;
    this.running = true;
    void this.run();
  }

  pause() {
    clearTimeout(this.timer);
    this.timer = undefined;
    this.wake_?.();
  }

  private sleep(ms: number): Promise<void> {
    return new Promise((resolve) => {
      const done = () => {
        clearTimeout(this.timer);
        this.timer = undefined;
        this.wake_ = undefined;
        resolve();
      };
      this.wake_ = done;
      this.timer = setTimeout(done, ms);
    });
  }

  private async run() {
    try {
      await this.loop();
    } finally {
      this.running = false;
    }
  }

  private async loop() {
    let first = true;
    while (this.wanted()) {
      const api = this.api();
      if (!api) {
        this.offline = true;
        return;
      }
      let page;
      try {
        const idle = this.session ? IDLE.has(this.session.state) : false;
        page = await api.acpEvents(this.id, this.view.cursor, first || idle || !this.loaded ? 0 : WAIT_MS);
      } catch (e) {
        if (e instanceof DaemonError && e.status === 404) {
          this.gone = true;
          return;
        }
        this.offline = true;
        this.failure = message(e);
        const delay = BACKOFF_MS[Math.min(this.failures++, BACKOFF_MS.length - 1)];
        await this.sleep(delay);
        continue;
      }
      first = false;
      this.failures = 0;
      this.offline = false;
      this.failure = null;
      if (this.disposed) return;
      if (page.gap) {
        this.view = EMPTY_VIEW;
        this.loaded = false;
        continue;
      }
      this.view = reduce(this.view, page.events);
      this.loaded = true;
      if (needsSession(page, this.session)) void this.refresh();
      if (!page.events.length && IDLE.has(page.state)) {
        if (this.grace-- <= 0) return;
        await this.sleep(IDLE_RETRY_MS);
      }
    }
  }

  refresh(): Promise<void> {
    if (this.refreshing) {
      this.again = true;
      return this.refreshing;
    }
    let settled = false;
    const go = async () => {
      try {
        do {
          this.again = false;
          const api = this.api();
          if (!api) return;
          try {
            const s = await api.acpSession(this.id);
            if (this.disposed) return;
            this.session = s;
            acpTitles.set(this.id, titleOf(s));
          } catch (e) {
            if (e instanceof DaemonError && e.status === 404) this.gone = true;
          }
        } while (this.again);
      } finally {
        settled = true;
        this.refreshing = null;
      }
    };
    const p = go();
    if (!settled) this.refreshing = p;
    return p;
  }

  private need(): AcpApi {
    const a = this.api();
    if (!a) throw new Error('not connected');
    return a;
  }

  private async act<T>(f: (a: AcpApi) => Promise<T>): Promise<T> {
    this.grace = 5;
    try {
      return await f(this.need());
    } finally {
      await this.refresh();
      this.wake();
    }
  }

  send = (text: string) => this.act((a) => a.acpPrompt(this.id, text));
  cancel = () => this.act((a) => a.acpCancel(this.id));
  stop = () => this.act((a) => a.acpStop(this.id));
  resume = () => this.act((a) => a.acpResume(this.id));
  authenticate = (methodId: string) => this.act((a) => a.acpAuthenticate(this.id, methodId));
  setMode = (modeId: string) => this.act((a) => a.acpConfig(this.id, { modeId }));
  answer = (reqId: string, optionId: string | null) => this.act((a) => a.acpPermission(this.id, reqId, optionId === null ? { cancelled: true } : { optionId }));

  dispose() {
    this.disposed = true;
    this.off?.();
    this.pause();
  }
}

const feeds = new Map<string, AcpFeed>();

export function acpFeed(id: string, api: () => AcpApi | null): AcpFeed {
  const hit = feeds.get(id);
  if (hit) {
    feeds.delete(id);
    feeds.set(id, hit);
    return hit;
  }
  const feed = new AcpFeed(id, api);
  feeds.set(id, feed);
  for (const [k, f] of feeds) {
    if (feeds.size <= MAX_FEEDS) break;
    if (!f.attached && k !== id) {
      f.dispose();
      feeds.delete(k);
    }
  }
  return feed;
}

export function forgetAcpFeed(id: string) {
  feeds.get(id)?.dispose();
  feeds.delete(id);
}

export function resetAcpFeeds() {
  for (const f of feeds.values()) f.dispose();
  feeds.clear();
}

export function acpFeedCount(): number {
  return feeds.size;
}

let titlesLoading = false;
let titlesAt = -Infinity;
export const TITLES_COOLDOWN_MS = 10_000;

export function ensureAcpTitles(api: (() => Pick<Api, 'acpSessions'> | null) | null, now: () => number = Date.now) {
  const a = api?.();
  if (!a || titlesLoading || now() - titlesAt < TITLES_COOLDOWN_MS) return;
  titlesLoading = true;
  titlesAt = now();
  a.acpSessions()
    .then((list) => {
      for (const s of list) acpTitles.set(s.id, titleOf(s));
    })
    .catch(() => {})
    .finally(() => (titlesLoading = false));
}

export function resetAcpTitles() {
  acpTitles.clear();
  titlesAt = -Infinity;
  titlesLoading = false;
}
