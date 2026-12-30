export interface RawTransport {
  write(data: Uint8Array): void;
  onData: ((data: Uint8Array) => void) | null;
  onClose: ((reason?: string) => void) | null;
  close(): void;
}

export type KeyAlgorithm = 'ssh-ed25519' | 'ecdsa-sha2-nistp256';

export interface SigningKey {
  algorithm: KeyAlgorithm;
  publicKeyBlob: Uint8Array;
  sign(data: Uint8Array): Promise<Uint8Array>;
}

export interface HostKeyInfo {
  algorithm: string;
  blob: Uint8Array;
  fingerprint: string;
}

export interface SshOptions {
  user: string;
  key: SigningKey;
  verifyHostKey(info: HostKeyInfo): Promise<boolean>;
  keepAliveMs?: number;
}

export interface SshChannel {
  write(data: Uint8Array): Promise<void>;
  onData: ((d: Uint8Array) => void) | null;
  onStderr: ((d: Uint8Array) => void) | null;
  onEof: (() => void) | null;
  onClose: ((exitStatus?: number) => void) | null;
  sendEof(): void;
  close(): void;
}

export interface SshSession {
  exec(command: string): Promise<SshChannel>;
  onClose: ((reason?: string) => void) | null;
  close(): void;
}
