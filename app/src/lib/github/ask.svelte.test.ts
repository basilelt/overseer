import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import type { ReviewRequest } from './types';

const pr = (number: number) => ({ repo: 'acme/api', number, url: 'u', baseRefName: 'main' }) as ReviewRequest;
const event = (number: number, accept = `c${number} main`) => ({ code: 'agent_config', repo: 'acme/api', number, files: [`f${number}`], accept });

let ask: typeof import('./ask.svelte');
const load = async () => {
  vi.resetModules();
  ask = await import('./ask.svelte');
};
const question = (n: number, host = 'h', accept?: string) => {
  ask.asked.set(`${host} acme/api#${n}`, { pr: pr(n), autoApprove: false, host });
  return ask.askConfig(event(n, accept), host);
};

beforeEach(async () => {
  const kv = new Map<string, string>();
  vi.stubGlobal('sessionStorage', { getItem: (k: string) => kv.get(k) ?? null, setItem: (k: string, v: string) => kv.set(k, v) });
  await load();
});

afterEach(() => {
  vi.unstubAllGlobals();
  vi.resetModules();
});

it('keeps the question on screen and shows the next one after it', () => {
  expect(question(1)).toBe(true);
  expect(question(2)).toBe(true);
  expect(ask.review.of('h')?.pr.number).toBe(1);
  expect(ask.askConfig(event(2), 'h')).toBe(true);
  ask.review.done(ask.review.of('h')!);
  expect(ask.review.of('h')).toMatchObject({ files: ['f2'], accept: 'c2 main' });
  ask.review.done(ask.review.of('h')!);
  expect(ask.review.of('h')).toBeNull();
});

it('replaces a question of the same pull request in its place', () => {
  question(1);
  question(2);
  question(1, 'h', 'newer main');
  expect(ask.review.of('h')).toMatchObject({ pr: { number: 1 }, accept: 'newer main' });
});

it('shows every open question again after a reload, and none that was answered', async () => {
  question(1);
  question(2);
  await load();
  expect(ask.review.of('h')).toMatchObject({ pr: { number: 1 }, accept: 'c1 main', host: 'h' });
  ask.review.done(ask.review.of('h')!);
  await load();
  expect(ask.review.of('h')?.pr.number).toBe(2);
  ask.review.clear();
  await load();
  expect(ask.review.of('h')).toBeNull();
});

it('shows the question of the computer in use', () => {
  question(1, 'a');
  question(2, 'b');
  expect(ask.review.of('b')?.pr.number).toBe(2);
  expect(ask.review.of('a')?.pr.number).toBe(1);
  question(2, 'a');
  ask.review.done(ask.review.of('a')!);
  expect(ask.review.of('a')?.pr.number).toBe(2);
  expect(ask.review.of('b')?.pr.number).toBe(2);
});

it('knows an answered question when the daemon sends it again after a reload', async () => {
  question(1);
  ask.review.done(ask.review.of('h')!);
  await load();
  expect(ask.askConfig(event(1), 'h')).toBe(true);
  expect(ask.review.of('h')).toBeNull();
  expect(ask.askConfig(event(1, 'other head main'), 'h')).toBe(false);
});
