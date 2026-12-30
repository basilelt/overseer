// @vitest-environment happy-dom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount, type Component } from 'svelte';
import { app } from '../../state.svelte';
import { feedback } from '../../feedback/feedback.svelte';
import { settings } from '../../settings/settings.svelte';
import FeedbackSheet from './FeedbackSheet.svelte';
import SettingsDialog from './SettingsDialog.svelte';

let comp: Record<string, unknown> | null = null;

function show(c: Component<any>, props = {}) {
  comp = mount(c, { target: document.body, props });
  flushSync();
}

function close() {
  if (comp) unmount(comp);
  comp = null;
}

afterEach(() => {
  close();
  feedback.close();
  Object.assign(settings, { recentHosts: [], agentForward: undefined, feedbackNoDiagnostics: undefined });
  vi.restoreAllMocks();
});

describe('including diagnostics', () => {
  const kind = (name: string) => [...document.querySelectorAll<HTMLButtonElement>('[role=radio]')].find((b) => b.textContent === name)!;
  const box = () => document.querySelector<HTMLInputElement>('input.switch')!;
  const press = (el: HTMLElement) => {
    el.click();
    flushSync();
  };

  beforeEach(() => {
    feedback.show({ kind: 'bug' });
    show(FeedbackSheet);
  });

  it('follows the type of report until it is switched off', () => {
    expect(box().checked).toBe(true);
    press(kind('Idea'));
    expect(box().checked).toBe(false);
    press(kind('Bug'));
    expect(box().checked).toBe(true);
  });

  it('stays off once switched off, for every type and for the next report', () => {
    press(box());
    for (const k of ['Other', 'Idea', 'Bug']) {
      press(kind(k));
      expect(box().checked).toBe(false);
    }
    close();
    show(FeedbackSheet);
    expect(box().checked).toBe(false);
    press(box());
    press(kind('Other'));
    expect(box().checked).toBe(true);
  });
});

describe('forwarding the ssh agent to a host', () => {
  const rows = () => [...document.querySelectorAll<HTMLLIElement>('.hosts li')];

  beforeEach(() => {
    settings.recentHosts = ['prod', 'gpu'].map((host) => ({ kind: 'ssh', host, label: host }));
    settings.agentForward = { prod: false };
    show(SettingsDialog, { onclose: () => {} });
    [...document.querySelectorAll('button')].find((b) => b.textContent?.trim() === 'Connection')!.click();
    flushSync();
  });

  it('has a switch only for the hosts whose config asks for it', () => {
    expect(rows().map((r) => !!r.querySelector('input'))).toEqual([true, false]);
    rows()[0].querySelector('input')!.click();
    flushSync();
    expect(settings.agentForward).toEqual({ prod: true });
  });

  it('forgets the choice with the host', () => {
    rows()[0].querySelector('button')!.click();
    flushSync();
    expect(settings.recentHosts.map((h) => h.host)).toEqual(['gpu']);
    expect(settings.agentForward).toEqual({});
  });
});
