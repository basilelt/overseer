import { describe, expect, it } from 'vitest';
import { daemonErrorText, errorText } from './error-text';

describe('errorText', () => {
  it('takes the message of an error', () => {
    expect(errorText(new Error('boom'))).toBe('boom');
    expect(errorText({ message: 'plain object' })).toBe('plain object');
  });

  it('stringifies anything without a message', () => {
    expect(errorText('text')).toBe('text');
    expect(errorText(null)).toBe('null');
    expect(errorText(undefined)).toBe('undefined');
    expect(errorText(7)).toBe('7');
  });

  it('keeps an empty message', () => {
    expect(errorText(new Error(''))).toBe('');
  });
});

describe('daemonErrorText', () => {
  it("prefers the daemon body's error over the message", () => {
    expect(daemonErrorText({ message: 'HTTP 400', body: { error: 'bad name' } })).toBe('bad name');
  });

  it('falls back to the message without a body error', () => {
    expect(daemonErrorText({ message: 'HTTP 500', body: {} })).toBe('HTTP 500');
    expect(daemonErrorText(new Error('down'))).toBe('down');
    expect(daemonErrorText(undefined)).toBe('undefined');
  });
});
