import { readFileSync } from 'node:fs';
import { describe, expect, it } from 'vitest';
import { WORKLET_NAME, WORKLET_URL } from './worklet';

describe('voice worklet', () => {
  it('is loaded from a same-origin file, never a blob or data URL the app CSP would refuse', () => {
    expect(WORKLET_URL()).toMatch(/^https?:\/\/[^/]+(\/.*)?\/voice-worklet\.js$/);
  });

  it('resolves against the page base so the web build under a sub-path still finds it', () => {
    expect(WORKLET_URL()).toBe(new URL(`${import.meta.env.BASE_URL}voice-worklet.js`, 'http://localhost/').href);
  });

  it('ships a processor registered under the name the microphone uses', () => {
    const src = readFileSync('public/voice-worklet.js', 'utf8');
    expect(src).toContain(`registerProcessor('${WORKLET_NAME}'`);
  });
});
