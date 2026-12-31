import { afterEach, expect, it } from 'vitest';
import { askConfig, asked, review } from './ask.svelte';
import type { ReviewRequest } from './types';

const pr = (number: number) => ({ repo: 'acme/api', number, url: 'u', baseRefName: 'main' }) as ReviewRequest;
const event = (number: number, accept = `c${number} main`) => ({ code: 'agent_config', repo: 'acme/api', number, files: [`f${number}`], accept });
const wait = (n: number) => asked.set(`acme/api#${n}`, { pr: pr(n), autoApprove: false, host: 'h' });

afterEach(() => {
  while (review.ask) review.ask = null;
  asked.clear();
});

it('keeps the question on screen and shows the next one after it', () => {
  for (const n of [1, 2]) wait(n);
  expect(askConfig(event(1), 'h')).toBe(true);
  expect(askConfig(event(2), 'h')).toBe(true);
  expect(review.ask?.pr.number).toBe(1);
  expect(askConfig(event(2), 'h')).toBe(true);
  review.ask = null;
  expect(review.ask).toMatchObject({ files: ['f2'], accept: 'c2 main' });
  review.ask = null;
  expect(review.ask).toBeNull();
});

it('replaces a question of the same pull request in its place', () => {
  for (const n of [1, 2]) {
    wait(n);
    askConfig(event(n), 'h');
  }
  wait(1);
  askConfig(event(1, 'newer main'), 'h');
  expect(review.ask).toMatchObject({ pr: { number: 1 }, accept: 'newer main' });
});
