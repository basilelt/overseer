import type { DaemonClient } from '../daemon/client';
import type { DeviceKey } from '../types';
import { keyImportReason } from './key-errors';

const message = (e: unknown) => String((e as Error)?.message ?? e);

export type KeyErrorText = (reason: 'encrypted' | 'unsupported' | 'invalid') => string;

export class WebKeyModel {
  key = $state<DeviceKey | null>(null);
  error = $state<string | null>(null);
  armed = $state(false);
  importing = $state(false);
  pem = $state('');
  expanded = $state(false);

  constructor(
    private readonly client: () => DaemonClient | null,
    private readonly reasonText: KeyErrorText,
  ) {}

  private async run(go: () => Promise<DeviceKey | undefined> | undefined): Promise<void> {
    this.error = null;
    try {
      this.key = (await go()) ?? this.key;
    } catch (e) {
      const reason = keyImportReason(e);
      this.error = reason ? this.reasonText(reason) : message(e);
    }
  }

  load(): Promise<void> {
    return this.run(() => this.client()?.deviceKey());
  }

  async renew(): Promise<void> {
    if (!this.armed) {
      this.armed = true;
      return;
    }
    this.armed = false;
    await this.run(() => this.client()?.newDeviceKey('ed25519'));
  }

  async doImport(): Promise<void> {
    await this.run(() => this.client()?.importDeviceKey?.(this.pem));
    if (!this.error) {
      this.pem = '';
      this.importing = false;
    }
  }
}
