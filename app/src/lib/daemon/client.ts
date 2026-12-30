import * as CMD from './tauri-commands';
import type { ConnState, DaemonEvent, DeviceKey, KeystoreState, Forward, HostTarget, LocalNetworkReport, PlatformInfo, PortSettings, PortsState, SavedHost, SshHost, UploadProgress, UploadResult } from '../types';
import { isDemo } from './demo';
import { isTauri } from '../platform';

export interface CellSize {
  width: number;
  height: number;
}

export interface TermIO {
  write(data: string): void;
  resize(cols: number, rows: number, cell?: CellSize): void;
  background?(on: boolean): void;
  close(): void;
}

export interface ConnectOptions {
  serverBinDir?: string;
  forwardAgent?: boolean;
}

export interface DaemonClient {
  readonly kind: 'tauri' | 'mock' | 'web';
  request<T = unknown>(method: string, path: string, body?: unknown): Promise<T>;
  fetchBytes(path: string): Promise<ArrayBuffer>;
  // A client that receives events in bursts hands each burst to onBatch, when given, instead of
  // calling onEvent once per event.
  subscribe(onEvent: (e: DaemonEvent) => void, onBatch?: (events: DaemonEvent[]) => void): () => void;
  /** `onReplay` says how many bytes of history come first, before any data. A daemon before 1.0 does not say. */
  attachTerm(termId: string, onData: (bytes: Uint8Array) => void, onClose?: () => void, onReplay?: (bytes: number) => void): Promise<TermIO>;
  connect(target: HostTarget, onState: (s: ConnState) => void, opts?: ConnectOptions): Promise<void>;
  disconnect(): Promise<void>;
  dropSlots?(): Promise<void>;
  sshHosts(): Promise<SshHost[]>;
  watchPorts(onState: (s: PortsState) => void): () => void;
  configurePorts(s: PortSettings): Promise<void>;
  forwardPort(remotePort: number, localPort?: number | null): Promise<Forward>;
  unforwardPort(remotePort: number): Promise<void>;
  answerPrompt(id: number, answer: string | null): Promise<void>;
  localNetworkStatus(host?: string | null): Promise<LocalNetworkReport>;
  openLocalNetworkSettings(): Promise<void>;
  platform(): Promise<PlatformInfo>;
  wake(): Promise<void>;
  restartServer(): Promise<void>;
  deviceKey(): Promise<DeviceKey>;
  newDeviceKey(kind: string, replace?: boolean): Promise<DeviceKey>;
  forgetPreviousDeviceKey(): Promise<DeviceKey>;
  sendDeviceKey(id: string): Promise<DeviceKey>;
  removeOldDeviceKey(id: string): Promise<DeviceKey>;
  savedHosts(): Promise<SavedHost[]>;
  saveHost(host: SavedHost): Promise<SavedHost[]>;
  deleteHost(id: string): Promise<SavedHost[]>;
  forgetHostKey(id: string): Promise<void>;
  copyText(text: string): Promise<void>;
  pasteText(): Promise<string>;
  uploadFile(path: string, onProgress?: (p: UploadProgress) => void): Promise<UploadResult>;
  savePaste(name: string, bytes: Uint8Array): Promise<string>;
  saveDownload(name: string, bytes: Uint8Array): Promise<string>;
  keystoreState?(): Promise<KeystoreState>;
  importDeviceKey?(pem: string): Promise<DeviceKey>;
}

export class DaemonError extends Error {
  constructor(
    public status: number,
    message: string,
    public body?: unknown,
  ) {
    super(message);
  }
}

export function daemonError(status: number, body: unknown): DaemonError {
  const message = typeof body === 'object' && body && 'error' in body ? String(body.error) : `HTTP ${status}`;
  return new DaemonError(status, message, body);
}

export const isWebBuild = (): boolean => import.meta.env.VITE_WEB === '1';

export function mockSelected(): boolean {
  return isDemo() || import.meta.env.VITE_MOCK === '1' || (!isTauri() && !isWebBuild());
}

export function isMockClient(c: Pick<DaemonClient, 'kind'> | null | undefined): boolean {
  return c?.kind === 'mock';
}

export function isWebClient(c: Pick<DaemonClient, 'kind'> | null | undefined): boolean {
  return c?.kind === 'web';
}

let current: DaemonClient | undefined;

async function demoClient(): Promise<DaemonClient> {
  const { MockDaemon } = await import('./mock');
  if (!isTauri()) return new MockDaemon();
  const { invoke } = await import('@tauri-apps/api/core');
  const platform = await invoke<PlatformInfo>(CMD.appPlatform).catch(() => undefined);
  const m = new MockDaemon({ platform });
  m.copyText = async (text) => void (await invoke(CMD.clipboardWriteText, { text }));
  m.pasteText = () => invoke<string>(CMD.clipboardReadText);
  m.saveDownload = (name, bytes) => invoke<string>(CMD.saveDownload, bytes, { headers: { 'x-name': encodeURIComponent(name) } });
  return m;
}

export async function getClient(): Promise<DaemonClient> {
  if (current) return current;
  if (isDemo()) return (current = await demoClient());
  if (import.meta.env.VITE_WEB === '1' && !mockSelected()) return (current = new (await import('../web/daemon')).WebDaemon());
  current = mockSelected() ? new (await import('./mock')).MockDaemon() : new (await import('./tauri-client')).TauriDaemon();
  return current;
}

export function setClient(c: DaemonClient) {
  current = c;
}
