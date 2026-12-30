import { afterEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount, type Component } from 'svelte';
import { app } from '../state.svelte';
import { pages } from '../session/session-pages.svelte';
import type { LocalLine, Task } from '../types';
import TaskCard from './kanban/TaskCard.svelte';
import KanbanView from './kanban/KanbanView.svelte';
import TabBar from './workspace/TabBar.svelte';
import SessionWeb from './browser/SessionWeb.svelte';

const before = { data: app.data, selectedKey: app.selectedKey };
const open: Record<string, unknown>[] = [];

function show(component: unknown, props: Record<string, unknown>) {
  open.push(mount(component as Component<Record<string, unknown>>, { target: document.body, props }));
  flushSync();
}

const press = (el: Element, key: string) => el.dispatchEvent(new KeyboardEvent('keydown', { key, bubbles: true, cancelable: true }));

afterEach(() => {
  open.splice(0).forEach((c) => unmount(c));
  document.body.innerHTML = '';
  Object.assign(app, before);
  vi.restoreAllMocks();
});

describe('keys pressed on a button inside a row', () => {
  it('press the button of a task card, not the card', () => {
    const task = { id: 't1', number: 1, title: 'T', description: '', status: 'pending', project: '/p', agent: 'claude', model: '', branch: '', ticketKey: '', error: '', note: '', createdAt: '2026-11-05T10:00:00Z', updatedAt: '2026-11-05T10:00:00Z', dependsOn: [] } as unknown as Task;
    const onkeydown = vi.fn();
    show(TaskCard, { task, color: 'red', status: { kind: 'none' }, onkeydown, ondetail: () => {}, ondelete: () => {} });
    const card = document.querySelector('[data-task]')!;
    const button = card.querySelector('button')!;
    press(button, 'Enter');
    press(button, ' ');
    expect(onkeydown).not.toHaveBeenCalled();
    press(button, 'ArrowDown');
    press(card, 'Enter');
    expect(onkeydown).toHaveBeenCalledTimes(2);
  });

  it('put down a card picked up with the keyboard', () => {
    const task = { id: 't1', number: 1, title: 'T', description: '', status: 'pending', project: '/p', agent: 'claude', model: '', effort: 'medium', rank: 1, station: '', createdAt: '2026-11-05T10:00:00Z', updatedAt: '2026-11-05T10:00:00Z' } as Task;
    app.data = { ...app.data, tasks: [task] };
    show(KanbanView, {});
    const card = document.querySelector('[data-task="t1"]')!;
    press(card, ' ');
    flushSync();
    expect(card.getAttribute('aria-grabbed')).toBe('true');
    card.querySelector<HTMLElement>('button')!.click();
    flushSync();
    expect(document.querySelector('[aria-grabbed="true"]')).toBeNull();
  });

  it('press the close button of a session tab without selecting it', () => {
    const line = (id: string): LocalLine => ({ line: { id, agent: 'claude', state: 'active', lastActivityAt: '2026-11-05T10:00:00Z' }, local: { title: id } });
    app.data = { ...app.data, lines: [line('l1'), line('l2')] };
    app.selectedKey = 'line:l1';
    show(TabBar, { pane: { tabs: ['line:l1', 'line:l2'], active: 'line:l1' }, index: 0, focused: true, canClose: true });
    const tab = document.querySelector('[data-tab="line:l2"]')!;
    press(tab.querySelector('button.x')!, 'Enter');
    expect(app.selectedKey).toBe('line:l1');
    press(tab, 'Enter');
    expect(app.selectedKey).toBe('line:l2');
  });

  it('press the close button of a web page without selecting it', () => {
    pages.attach('line:l1', 'https://a.example');
    pages.attach('line:l1', 'https://b.example');
    const select = vi.spyOn(pages, 'select');
    show(SessionWeb, { sessionKey: 'line:l1' });
    const tab = document.querySelector('.pg')!;
    press(tab.querySelector('button.x')!, 'Enter');
    expect(select).not.toHaveBeenCalled();
    press(tab, 'Enter');
    expect(select).toHaveBeenCalledOnce();
  });
});
