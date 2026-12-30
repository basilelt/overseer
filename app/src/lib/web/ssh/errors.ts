export type SshErrorCode = 'protocol' | 'host-key' | 'auth' | 'closed' | 'unsupported' | 'channel';

export class SshError extends Error {
  constructor(
    readonly code: SshErrorCode,
    message: string,
  ) {
    super(message);
  }
}
