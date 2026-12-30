import { describe, expect, it } from 'vitest';
import { en } from '../i18n/en';
import { FATAL_CODES, WebError, errorCode, type WebErrorCode } from './errors';

const CODES = Object.keys(en)
  .filter((k) => k.startsWith('webssh.err.'))
  .map((k) => k.slice('webssh.err.'.length)) as WebErrorCode[];

describe('WebError', () => {
  it('has a message for every code, with its parameters filled in', () => {
    expect(CODES.length).toBeGreaterThan(10);
    for (const code of CODES) {
      const e = new WebError(code, { host: 'box:22', url: 'wss://r/ssh', platform: 'linux-x86_64', now: 'N', was: 'W', detail: 'd', line: 'l' });
      expect(e.code).toBe(code);
      expect(e.message).not.toMatch(/\{\w+\}|webssh\.err/);
    }
  });

  it('carries its code and message into an Error', () => {
    const e = new WebError('timeout', { host: 'box.lan' });
    expect(e).toBeInstanceOf(Error);
    expect(e.message).toBe('box.lan did not answer in time');
  });

  it('reads the code back only from its own errors', () => {
    expect(errorCode(new WebError('noRelay'))).toBe('noRelay');
    expect(errorCode(new Error('noRelay'))).toBeUndefined();
    expect(errorCode('noRelay')).toBeUndefined();
  });

  it('treats only the errors a retry cannot fix as fatal', () => {
    for (const c of ['hostKeyChanged', 'deviceKey', 'notInstalled', 'noRelay'] as const) expect(FATAL_CODES).toContain(c);
    for (const c of ['timeout', 'relayUnreachable', 'notReachable', 'noAnswer', 'noDaemon', 'badAnswer'] as const) expect(FATAL_CODES).not.toContain(c);
  });
});
