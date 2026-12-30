import { afterEach, describe, expect, it } from 'vitest';
import { clearProgressOpen, progressOpen, setProgressOpen } from './progress-open';

afterEach(clearProgressOpen);

describe('progress strip open state', () => {
  it('is closed by default and remembered per session', () => {
    expect(progressOpen('a')).toBe(false);
    setProgressOpen('a', true);
    expect(progressOpen('a')).toBe(true);
    expect(progressOpen('b')).toBe(false);
  });

  it('forgets a session once it is collapsed again', () => {
    setProgressOpen('a', true);
    setProgressOpen('a', false);
    expect(progressOpen('a')).toBe(false);
  });
});
