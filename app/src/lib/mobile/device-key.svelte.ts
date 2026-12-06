import type { DaemonClient } from '../daemon/client';
import type { DeviceKey } from '../types';

export const KEY_KINDS = ['rsa-3072', 'rsa-4096', 'ecdsa-p384', 'ed25519'] as const;
export const DEFAULT_KIND = 'rsa-3072';
export const RECOMMENDED_KIND = 'rsa-3072';
export const DISCOURAGED_KIND = 'ed25519';

const LABELS: Record<string, string> = {
  'rsa-3072': 'RSA 3072',
  'rsa-4096': 'RSA 4096',
  'ecdsa-p384': 'ECDSA P-384',
  'ecdsa-p256': 'ECDSA P-256',
  'ecdsa-p521': 'ECDSA P-521',
  ed25519: 'Ed25519',
};

export function kindLabel(kind: string): string {
  return LABELS[kind] ?? kind;
}

const message = (e: unknown) => String((e as Error)?.message ?? e);

export class DeviceKeyModel {
  key = $state<DeviceKey | null>(null);
  error = $state<string | null>(null);
  kind = $state<string>(DEFAULT_KIND);
  open = $state(false);
  armed = $state(false);
  busy = $state(false);

  constructor(private readonly client: () => DaemonClient | null) {}

  async load(): Promise<void> {
    try {
      this.key = (await this.client()?.deviceKey()) ?? null;
    } catch (e) {
      this.error = message(e);
    }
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
      const next = await this.client()?.newDeviceKey(this.kind);
      if (next) this.key = next;
      this.open = false;
    } catch (e) {
      this.error = message(e);
    } finally {
      this.busy = false;
    }
  }

  async forgetPrevious(): Promise<void> {
    if (this.busy) return;
    this.error = null;
    try {
      const next = await this.client()?.forgetPreviousDeviceKey();
      if (next) this.key = next;
    } catch (e) {
      this.error = message(e);
    }
  }
}
