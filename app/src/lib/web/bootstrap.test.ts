import { describe, expect, it } from 'vitest';
import { text, utf8 } from './bytes';
import { COMMAND, LineWaiter, SCRIPT, isBanner, isHello, parseHello } from './bootstrap';

describe('bootstrap script', () => {
  it('is one line without single quotes, so it survives exec sh -c quoting', () => {
    expect(SCRIPT).not.toContain("'");
    expect(SCRIPT).not.toContain('\n');
    expect(COMMAND).toBe(`exec sh -c '${SCRIPT}'`);
  });

  it('ends in the proxy and reads the control line after the hello', () => {
    expect(SCRIPT.indexOf('SB:HELLO')).toBeLessThan(SCRIPT.indexOf('read c s h'));
    expect(SCRIPT.endsWith('exec "$b" proxy')).toBe(true);
  });
});

describe('parseHello', () => {
  it('reads the platform and installed version', () => {
    expect(parseHello('SB:HELLO Linux x86_64 0.40.5')).toEqual({ kind: 'ready', platform: 'linux-x86_64', version: '0.40.5' });
    expect(parseHello('SB:HELLO Darwin arm64 -')).toEqual({ kind: 'ready', platform: 'darwin-arm64', version: null });
  });

  it('reads an error line and ignores anything else', () => {
    expect(parseHello('SB:ERROR boom')).toEqual({ kind: 'error', message: 'boom' });
    expect(parseHello('welcome to host')).toBeNull();
    expect(parseHello('SB:HELLO Linux')).toBeNull();
  });
});

describe('LineWaiter', () => {
  it('skips lines before the wanted one and hands back what follows', () => {
    const w = new LineWaiter(isHello);
    expect(w.push(utf8('Last login: today\nmotd'))).toBeNull();
    const r = w.push(utf8('\r\nSB:HELLO Linux x86_64 1\r\nextra'));
    expect(r?.line).toBe('SB:HELLO Linux x86_64 1');
    expect(text(r!.rest)).toBe('extra');
  });

  it('recognises the mux banner and an error in its place', () => {
    expect(isBanner('SB:MUX 1')).toBe(true);
    expect(isBanner('SB:ERROR no')).toBe(true);
    expect(isBanner('SB:MUX 2')).toBe(false);
  });
});
