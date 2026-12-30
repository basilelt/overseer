import type { DaemonClient } from '../daemon/client';
import type { DeviceKey, DeviceKeyHost, SavedHost } from '../types';
import { errorText } from '../error-text';

export const KEY_KINDS = ['mldsa44-ed25519', 'rsa-3072', 'rsa-4096', 'ecdsa-p384', 'ed25519'] as const;
export const DEFAULT_KIND = 'mldsa44-ed25519';
export const RECOMMENDED_KIND = 'mldsa44-ed25519';
export const DISCOURAGED_KIND = 'ed25519';
export const COLLAPSE_OVER = 120;

const LABELS: Record<string, string> = {
  'mldsa44-ed25519': 'ML-DSA-44 + Ed25519',
  'mldsa87-p384': 'ML-DSA-87 + P-384',
  'ecdsa-p256': 'ECDSA P-256',
  'ecdsa-p384': 'ECDSA P-384',
  'ecdsa-p521': 'ECDSA P-521',
  ed25519: 'Ed25519',
};

export function kindLabel(kind: string): string {
  const rsa = /^rsa-(\d+)$/.exec(kind);
  return LABELS[kind] ?? (rsa ? `RSA ${rsa[1]}` : kind);
}

export const isMldsa = (kind: string): boolean => kind.startsWith('mldsa');

export function shortKey(line: string): string {
  return line.length > COLLAPSE_OVER ? `${line.slice(0, 48)} … ${line.slice(-24)}` : line;
}

export type HostStatus = 'idle' | 'sending' | 'removing' | 'sent' | 'removed';

function omit<T>(o: Record<string, T>, id: string): Record<string, T> {
  const out = { ...o };
  delete out[id];
  return out;
}

export class DeviceKeyModel {
  key = $state<DeviceKey | null>(null);
  error = $state<string | null>(null);
  kind = $state<string>(DEFAULT_KIND);
  open = $state(false);
  armed = $state(false);
  busy = $state(false);
  expanded = $state(false);
  hosts = $state<SavedHost[]>([]);
  working = $state<Record<string, 'send' | 'remove'>>({});
  hostErrors = $state<Record<string, string>>({});
  forgetArmed = $state(false);

  constructor(private readonly client: () => DaemonClient | null) {}

  async load(): Promise<void> {
    this.error = null;
    this.armed = false;
    try {
      this.key = (await this.client()?.deviceKey()) ?? null;
    } catch (e) {
      this.error = errorText(e);
      return;
    }
    await this.loadHosts();
  }

  async loadHosts(): Promise<void> {
    try {
      this.hosts = (await this.client()?.savedHosts()) ?? [];
    } catch {
      this.hosts = [];
    }
  }

  hostState(id: string): DeviceKeyHost {
    return this.key?.hosts.find((h) => h.id === id) ?? { id, sent: false, accepted: [], oldRemoved: false };
  }

  hostStatus(id: string): HostStatus {
    if (this.working[id]) return this.working[id] === 'send' ? 'sending' : 'removing';
    const h = this.hostState(id);
    return h.oldRemoved ? 'removed' : h.sent ? 'sent' : 'idle';
  }

  get shown(): DeviceKey['keys'] {
    const keys = this.key?.keys ?? [];
    return [...keys.filter((k) => !isMldsa(k.kind)), ...keys.filter((k) => isMldsa(k.kind))];
  }

  fallbackOnly(id: string): boolean {
    const h = this.hostState(id);
    return !!this.key && isMldsa(this.key.keys[0]?.kind ?? '') && h.sent && !h.accepted.some(isMldsa);
  }

  pending(): SavedHost[] {
    return this.hosts.filter((h) => this.hostStatus(h.id) !== 'removed');
  }

  async send(id: string): Promise<void> {
    await this.hostCall(id, 'send', (c) => c.sendDeviceKey(id));
  }

  async removeOld(id: string): Promise<void> {
    await this.hostCall(id, 'remove', (c) => c.removeOldDeviceKey(id));
  }

  async sendAll(): Promise<void> {
    for (const h of this.hosts) if (!this.hostState(h.id).sent && !this.working[h.id]) await this.send(h.id);
  }

  private async hostCall(id: string, what: 'send' | 'remove', run: (c: DaemonClient) => Promise<DeviceKey>): Promise<void> {
    const c = this.client();
    if (!c || this.working[id]) return;
    this.forgetArmed = false;
    this.working = { ...this.working, [id]: what };
    this.hostErrors = omit(this.hostErrors, id);
    try {
      this.key = await run(c);
    } catch (e) {
      this.hostErrors = { ...this.hostErrors, [id]: errorText(e) };
    } finally {
      this.working = omit(this.working, id);
    }
  }

  disarmForget(): void {
    this.forgetArmed = false;
  }

  start(): void {
    this.error = null;
    this.armed = false;
    this.open = true;
  }

  pick(kind: string): void {
    this.kind = kind;
    this.armed = false;
  }

  cancel(): void {
    if (this.busy) return;
    this.armed = false;
    this.open = false;
  }

  async generate(): Promise<void> {
    if (this.busy) return;
    if (!this.armed) {
      this.armed = true;
      return;
    }
    this.armed = false;
    this.busy = true;
    this.error = null;
    try {
      const next = await this.client()?.newDeviceKey(this.kind, !this.key);
      if (next) this.key = next;
      this.open = false;
      this.hostErrors = {};
      void this.loadHosts();
    } catch (e) {
      this.error = errorText(e);
    } finally {
      this.busy = false;
    }
  }

  async forgetPrevious(): Promise<void> {
    if (this.busy) return;
    this.error = null;
    if (!this.forgetArmed) {
      this.forgetArmed = true;
      return;
    }
    this.forgetArmed = false;
    try {
      const next = await this.client()?.forgetPreviousDeviceKey();
      if (next) this.key = next;
    } catch (e) {
      this.error = errorText(e);
    }
  }
}
