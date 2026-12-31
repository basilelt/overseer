// @vitest-environment happy-dom
import { flushSync, mount, unmount } from 'svelte';
import { afterEach, expect, it, vi } from 'vitest';
import { setClient } from '../../daemon/client';
import { MockDaemon } from '../../daemon/mock';
import { hooks } from '../../hooks.svelte';
import { lifecycle } from '../../lifecycle/lifecycle.svelte';
import { settings } from '../../settings/settings.svelte';
import { en } from '../../i18n/en';
import { app } from '../../state.svelte';
import type { ConnState, HostTarget } from '../../types';
import { switchboard } from '../../switchboard.svelte';
import ServerSettings from './ServerSettings.svelte';
import SettingsDialog from './SettingsDialog.svelte';

const ROUTES: Record<string, unknown> = {
  '/v1/tasks/auto-organize': { enabled: true },
  '/v1/tasks/agent-tasks': { enabled: false },
  '/v1/proofs/pr-images': { value: true },
};

class Daemon extends MockDaemon {
  asked: string[] = [];
  held: Promise<void> | null = null;
  heldSet: Promise<void> | null = null;

  override async connect(target: HostTarget, onState: (s: ConnState) => void): Promise<void> {
    onState({ phase: 'connected', target });
  }

  override async request<T>(method: string, path: string, body?: unknown): Promise<T> {
    if (method !== 'GET' && path in ROUTES && this.heldSet) await this.heldSet;
    if (method !== 'GET' || !(path in ROUTES)) return super.request<T>(method, path, body);
    this.asked.push(path);
    if (!this.held) return super.request<T>(method, path, body);
    await this.held;
    return ROUTES[path] as T;
  }
}

let dialog: object | null = null;

async function open(d: Daemon, target: HostTarget) {
  setClient(d);
  app.client = d;
  await app.connect(target);
}

it('loads the status of the host it is on when that changes while it is open', async () => {
  await open(new Daemon({ live: false, delayMs: 0 }), { kind: 'ssh', host: 'a', label: 'a' });
  dialog = mount(SettingsDialog, { target: document.body, props: { onclose: () => {} } });
  const server = mount(ServerSettings, { target: document.body, props: {} });
  flushSync();
  await vi.waitFor(() => expect([hooks.host, switchboard.host, lifecycle.host]).toEqual(['ssh:a', 'ssh:a', 'ssh:a']));
  await open(new Daemon({ live: false, delayMs: 0 }), { kind: 'ssh', host: 'box', label: 'box' });
  flushSync();
  await vi.waitFor(() => expect([hooks.host, switchboard.host, lifecycle.host]).toEqual(['ssh:box', 'ssh:box', 'ssh:box']));
  await unmount(server);
});

afterEach(async () => {
  if (dialog) await unmount(dialog);
  dialog = null;
  await app.disconnect();
  settings.explicitlyDisconnected = false;
});

it('keeps the settings of the open host when the previous one answers late', async () => {
  let answer!: () => void;
  const a = new Daemon({ live: false, delayMs: 0 });
  a.held = new Promise((r) => (answer = r));
  await open(a, { kind: 'local', label: 'Local' });
  dialog = mount(SettingsDialog, { target: document.body, props: { onclose: () => {} } });
  flushSync();
  expect(a.asked).toHaveLength(3);
  const b = new Daemon({ live: false, delayMs: 0 });
  await open(b, { kind: 'ssh', host: 'box', label: 'box' });
  flushSync();
  const shown = () => ({ organize: settings.autoOrganize, tasks: settings.agentTasks, images: settings.proofImagesInPr });
  await vi.waitFor(() => expect(b.asked).toHaveLength(3));
  answer();
  await new Promise((r) => setTimeout(r));
  expect(shown()).toEqual({ organize: false, tasks: true, images: false });
});

function showAgents() {
  [...document.querySelectorAll<HTMLButtonElement>('button.cat')].find((b) => b.textContent?.includes(en['settings.cat.agents']))!.click();
  flushSync();
}

it.each(['saves it', 'refuses it'])('shows the choice of the open host when the previous one %s late', async (how) => {
  let end!: (v: void | Promise<never>) => void;
  const a = new Daemon({ live: false, delayMs: 0 });
  await open(a, { kind: 'local', label: 'Local' });
  dialog = mount(SettingsDialog, { target: document.body, props: { onclose: () => {} } });
  flushSync();
  showAgents();
  await vi.waitFor(() => expect(a.asked).toHaveLength(3));
  await new Promise((r) => setTimeout(r));
  const boxes = () => ['agent-tasks', 'proof-images'].map((n) => document.querySelector<HTMLInputElement>(`[data-tour="${n}"]`)!).concat([...document.querySelectorAll('label')].find((l) => l.textContent?.includes(en['settings.autoOrganize']))!.querySelector('input')!);
  expect(boxes().map((b) => b.checked)).toEqual([true, false, false]);
  a.heldSet = new Promise((r) => (end = r));
  for (const b of boxes()) b.click();
  const b = new Daemon({ live: false, delayMs: 0 });
  await open(b, { kind: 'ssh', host: 'box', label: 'box' });
  flushSync();
  await vi.waitFor(() => expect(b.asked).toHaveLength(3));
  await new Promise((r) => setTimeout(r));
  flushSync();
  expect(boxes().map((x) => x.checked)).toEqual([true, false, false]);
  end(how === 'refuses it' ? Promise.reject(new Error('no')) : undefined);
  await new Promise((r) => setTimeout(r));
  flushSync();
  expect(boxes().map((x) => x.checked)).toEqual([true, false, false]);
});

it('puts a choice back when its host refuses it', async () => {
  const a = new Daemon({ live: false, delayMs: 0 });
  await open(a, { kind: 'local', label: 'Local' });
  dialog = mount(SettingsDialog, { target: document.body, props: { onclose: () => {} } });
  flushSync();
  showAgents();
  await vi.waitFor(() => expect(a.asked).toHaveLength(3));
  await new Promise((r) => setTimeout(r));
  a.heldSet = Promise.reject(new Error('no'));
  const box = document.querySelector<HTMLInputElement>('[data-tour="agent-tasks"]')!;
  box.click();
  await new Promise((r) => setTimeout(r));
  flushSync();
  expect([box.checked, settings.agentTasks]).toEqual([true, true]);
});

it('says what Pi and Maki do without approval, and gives Pi no switch', async () => {
  await open(new Daemon({ live: false, delayMs: 0 }), { kind: 'local', label: 'Local' });
  dialog = mount(SettingsDialog, { target: document.body, props: { onclose: () => {} } });
  flushSync();
  showAgents();
  const row = (hint: string) => [...document.querySelectorAll('.row.nested')].find((r) => r.textContent?.includes(hint));
  await vi.waitFor(() => expect(row(en['settings.autoApprovePi'])).toBeTruthy());
  expect(row(en['settings.autoApprovePi'])!.querySelector('input')).toBeNull();
  expect(row(en['settings.autoApproveMaki'])!.querySelector('input')).not.toBeNull();
});
