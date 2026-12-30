import { eventBatcher } from './event-batch';
import * as CMD from './tauri-commands';
import { Channel, invoke } from '@tauri-apps/api/core';
import { DaemonError, daemonError, type ConnectOptions, type DaemonClient, type TermIO } from './client';
import type { ConnState, DaemonEvent, DeviceKey, KeystoreState, Forward, HostTarget, LocalNetworkReport, PlatformInfo, PortSettings, PortsState, SavedHost, SshHost, UploadProgress, UploadResult } from '../types';

const native = Uint8Array as unknown as { fromBase64?: (s: string) => Uint8Array };

export function fromBase64(s: string): Uint8Array {
  if (native.fromBase64) return native.fromBase64(s);
  const bin = atob(s);
  const out = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
  return out;
}

export type EventPiece = [text: string, last: boolean];

export function joinPieces<T>(push: (event: T) => void): (m: T | EventPiece) => void {
  let parts: string[] = [];
  return (m) => {
    if (!Array.isArray(m)) return push(m);
    parts.push(m[0]);
    if (!m[1]) return;
    const text = parts.join('');
    parts = [];
    try {
      push(JSON.parse(text) as T);
    } catch (e) {
      console.error('dropped a malformed daemon event', e);
    }
  };
}

interface RawResponse {
  status: number;
  body: unknown;
}

/** How long typed text waits for the write before it, in case that one never answers. */
export const WRITE_WAIT_MS = 3000;

export class TauriDaemon implements DaemonClient {
  readonly kind = 'tauri' as const;

  constructor(readonly slot: string | null = null) {}

  private s<T extends object>(args?: T): (T & { slot?: string }) | undefined {
    return this.slot ? ({ ...args, slot: this.slot } as T & { slot?: string }) : args;
  }

  async request<T>(method: string, path: string, body?: unknown): Promise<T> {
    const res = await invoke<RawResponse>(CMD.daemonRequest, this.s({ method, path, body: body ?? null }));
    if (res.status >= 400) throw daemonError(res.status, res.body);
    return res.body as T;
  }

  async fetchBytes(path: string): Promise<ArrayBuffer> {
    try {
      const onData = new Channel<ArrayBuffer | number[]>();
      const data = new Promise<ArrayBuffer>((resolve) => (onData.onmessage = (m) => resolve(m instanceof ArrayBuffer ? m : Uint8Array.from(m).buffer)));
      await invoke(CMD.daemonBytes, this.s({ path, onData }));
      return await data;
    } catch (e) {
      if (typeof e === 'object' && e && 'error' in e) throw new DaemonError(Number((e as { status?: number }).status ?? 0), String(e.error), e);
      throw new DaemonError(0, String(e));
    }
  }

  subscribe(onEvent: (e: DaemonEvent) => void, onBatch?: (events: DaemonEvent[]) => void): () => void {
    const channel = new Channel<DaemonEvent | EventPiece>();
    const batcher = eventBatcher<DaemonEvent>(onBatch ?? ((events) => events.forEach(onEvent)));
    channel.onmessage = joinPieces(batcher.push);
    const id = invoke<number>(CMD.daemonEvents, this.s({ onEvent: channel }));
    return () => {
      batcher.stop();
      id.then((sub) => invoke(CMD.daemonEventsStop, this.s({ sub }))).catch(() => {});
    };
  }

  async attachTerm(termId: string, onData: (bytes: Uint8Array) => void, onClose?: () => void, onReplay?: (bytes: number) => void): Promise<TermIO> {
    const channel = new Channel<string | number | number[]>();
    channel.onmessage = (m) => {
      if (typeof m === 'string') onData(fromBase64(m));
      else if (typeof m === 'number') onReplay?.(m);
      else if (m.length === 0) onClose?.();
    };
    const attach = await invoke<number>(CMD.termAttach, this.s({ termId, onData: channel }));
    // Tauri runs concurrent commands in any order, so typed text goes out one command at a time.
    let queued = '';
    let sending = 0;
    let turn = 0;
    let closed = false;
    const detach = () => void invoke(CMD.termDetach, this.s({ attach })).catch(() => {});
    const flush = () => {
      if (!queued) return closed ? detach() : undefined;
      const data = queued;
      queued = '';
      const mine = (sending = ++turn);
      const done = () => {
        clearTimeout(late);
        if (sending !== mine) return;
        sending = 0;
        flush();
      };
      const late = setTimeout(done, WRITE_WAIT_MS);
      invoke(CMD.termWrite, this.s({ attach, data })).then(done, done);
    };
    return {
      write: (data) => {
        if (closed) return;
        queued += data;
        if (!sending) flush();
      },
      resize: (cols, rows, cell) => void invoke(CMD.termResize, this.s({ attach, cols, rows, cellWidth: cell?.width, cellHeight: cell?.height })).catch(() => {}),
      background: (on) => void invoke(CMD.termBackground, this.s({ attach, background: on })).catch(() => {}),
      close: () => {
        if (closed) return;
        closed = true;
        if (!sending) flush();
      },
    };
  }

  async connect(target: HostTarget, onState: (s: ConnState) => void, opts: ConnectOptions = {}): Promise<void> {
    const channel = new Channel<ConnState>();
    channel.onmessage = onState;
    await invoke(CMD.connConnect, this.s({ target, onState: channel, serverBinDir: opts.serverBinDir ?? null, forwardAgent: opts.forwardAgent ?? false }));
  }

  async dropSlots(): Promise<void> {
    await invoke(CMD.connDropSlots);
  }

  async disconnect(): Promise<void> {
    await invoke(CMD.connDisconnect, this.s());
  }

  sshHosts(): Promise<SshHost[]> {
    return invoke<SshHost[]>(CMD.sshHosts);
  }

  watchPorts(onState: (s: PortsState) => void): () => void {
    const channel = new Channel<PortsState>();
    channel.onmessage = onState;
    const id = invoke<number>(CMD.portsWatch, this.s({ onState: channel }));
    return () => {
      id.then((sub) => invoke(CMD.portsWatchStop, this.s({ sub }))).catch(() => {});
    };
  }

  async configurePorts(settings: PortSettings): Promise<void> {
    await invoke(CMD.portsConfigure, this.s({ settings }));
  }

  forwardPort(remotePort: number, localPort: number | null = null): Promise<Forward> {
    return invoke<Forward>(CMD.portsForward, this.s({ remotePort, localPort }));
  }

  async unforwardPort(remotePort: number): Promise<void> {
    await invoke(CMD.portsUnforward, this.s({ remotePort }));
  }

  async answerPrompt(id: number, answer: string | null): Promise<void> {
    await invoke(CMD.connAnswer, this.s({ id, answer }));
  }

  localNetworkStatus(host: string | null = null): Promise<LocalNetworkReport> {
    return invoke<LocalNetworkReport>(CMD.localNetworkStatus, { host });
  }

  async openLocalNetworkSettings(): Promise<void> {
    await invoke(CMD.openLocalNetworkSettings);
  }

  platform(): Promise<PlatformInfo> {
    return invoke<PlatformInfo>(CMD.appPlatform);
  }

  async wake(): Promise<void> {
    await invoke(CMD.connWake, this.s());
  }

  async restartServer(): Promise<void> {
    await invoke(CMD.connRestartServer, this.s());
  }

  deviceKey(): Promise<DeviceKey> {
    return invoke<DeviceKey>(CMD.directDeviceKey);
  }

  newDeviceKey(kind: string, replace = false): Promise<DeviceKey> {
    return invoke<DeviceKey>(CMD.directDeviceKeyNew, { kind, replace });
  }

  forgetPreviousDeviceKey(): Promise<DeviceKey> {
    return invoke<DeviceKey>(CMD.directDeviceKeyForgetPrevious);
  }

  sendDeviceKey(id: string): Promise<DeviceKey> {
    return invoke<DeviceKey>(CMD.directDeviceKeySend, { id });
  }

  removeOldDeviceKey(id: string): Promise<DeviceKey> {
    return invoke<DeviceKey>(CMD.directDeviceKeyRemoveOld, { id });
  }

  keystoreState(): Promise<KeystoreState> {
    return invoke<KeystoreState>(CMD.directKeystoreState);
  }

  savedHosts(): Promise<SavedHost[]> {
    return invoke<SavedHost[]>(CMD.directHosts);
  }

  saveHost(host: SavedHost): Promise<SavedHost[]> {
    return invoke<SavedHost[]>(CMD.directHostSave, { host });
  }

  deleteHost(id: string): Promise<SavedHost[]> {
    return invoke<SavedHost[]>(CMD.directHostDelete, { id });
  }

  async forgetHostKey(id: string): Promise<void> {
    await invoke(CMD.directHostForgetKey, { id });
  }

  async copyText(text: string): Promise<void> {
    await invoke(CMD.clipboardWriteText, { text });
  }

  pasteText(): Promise<string> {
    return invoke<string>(CMD.clipboardReadText);
  }

  uploadFile(path: string, onProgress?: (p: UploadProgress) => void): Promise<UploadResult> {
    const channel = new Channel<UploadProgress>();
    channel.onmessage = (p) => onProgress?.(p);
    return invoke<UploadResult>(CMD.uploadFile, this.s({ path, onProgress: channel }));
  }

  savePaste(name: string, bytes: Uint8Array): Promise<string> {
    return invoke<string>(CMD.savePaste, bytes, { headers: { 'x-name': encodeURIComponent(name) } });
  }

  saveDownload(name: string, bytes: Uint8Array): Promise<string> {
    return invoke<string>(CMD.saveDownload, bytes, { headers: { 'x-name': encodeURIComponent(name) } });
  }
}
