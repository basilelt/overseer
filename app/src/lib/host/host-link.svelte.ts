import type { ConnectOptions, DaemonClient } from '../daemon/client';
import { EMPTY_SNAPSHOT, type Snapshot } from '../reduce';
import type { ConnState, DaemonEvent, HostTarget, Project } from '../types';
import { hostKey } from '../window';
import { EMPTY_WS, type WsData } from '../workspace/workspaces';

export type LinkChange = (link: HostLink, prev: Snapshot, next: Snapshot, e: DaemonEvent) => void;

export class HostLink {
  conn = $state<ConnState>({ phase: 'idle', target: { kind: 'local', label: 'Local' } });
  data = $state.raw<Snapshot>(EMPTY_SNAPSHOT);
  ws = $state.raw<WsData>(EMPTY_WS);
  projects = $state.raw<Project[]>([]);
  ready = $state(false);
  watching = $state(false);

  listener: ((s: ConnState, prev: ConnState) => void) | null = null;
  onChange: LinkChange | null = null;
  onPrompt: (() => void) | null = null;
  onAgentOff: (() => void) | null = null;
  off: (() => void) | null = null;
  reload: (() => void) | null = null;

  constructor(
    public target: HostTarget,
    readonly client: DaemonClient,
  ) {
    this.conn = { phase: 'idle', target };
  }

  get key(): string {
    return hostKey(this.target);
  }

  readonly onState = (s: ConnState) => {
    const prev = this.conn;
    this.conn = s;
    if (s.phase === 'connected') this.ready = true;
    this.listener?.(s, prev);
    if (s.prompt && s.prompt.id !== prev.prompt?.id && !this.listener) this.onPrompt?.();
    if (s.phase === 'connected' && s.agentForward === false) this.onAgentOff?.();
    if (this.watching && prev.phase === 'reconnecting' && s.phase === 'connected') this.reload?.();
  };

  async connect(opts: ConnectOptions = {}): Promise<void> {
    await this.client.connect(this.target, this.onState, opts);
    this.ready = true;
  }

  unwatch() {
    this.off?.();
    this.off = null;
    this.reload = null;
    this.watching = false;
  }

  async close() {
    this.unwatch();
    this.listener = null;
    this.onChange = null;
    this.onPrompt = null;
    this.onAgentOff = null;
    this.ready = false;
    this.conn = { phase: 'idle', target: this.target };
    await this.client.disconnect().catch(() => {});
  }
}
