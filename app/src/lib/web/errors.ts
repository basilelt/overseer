import '../i18n/parts/webssh.use';
import { t, type Key } from '../i18n.svelte';

export type WebErrorCode =
  | 'noRelay'
  | 'relayScheme'
  | 'relayUnreachable'
  | 'timeout'
  | 'cancelled'
  | 'notInstalled'
  | 'hostKeyChanged'
  | 'deviceKey'
  | 'hostKeyDeclined'
  | 'sshProtocol'
  | 'sshClosed'
  | 'sshUnsupported'
  | 'sshChannel'
  | 'noAnswer'
  | 'noDaemon'
  | 'badAnswer'
  | 'notConnected'
  | 'notReachable'
  | 'unknownServer'
  | 'noPortForward'
  | 'noRestart'
  | 'noKeyPush'
  | 'noKeyRemove'
  | 'pickFile';

export class WebError extends Error {
  constructor(
    readonly code: WebErrorCode,
    params?: Record<string, string | number>,
  ) {
    super(t(`webssh.err.${code}` as Key, params));
  }
}

export const FATAL_CODES: readonly WebErrorCode[] = ['noRelay', 'notInstalled', 'hostKeyChanged', 'hostKeyDeclined', 'deviceKey', 'noAnswer', 'noDaemon', 'badAnswer'];

export function errorCode(e: unknown): WebErrorCode | undefined {
  return e instanceof WebError ? e.code : undefined;
}
