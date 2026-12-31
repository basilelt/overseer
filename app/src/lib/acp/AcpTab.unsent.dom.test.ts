// @vitest-environment happy-dom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import AcpTab from './AcpTab.svelte';
import { acpFeed, resetAcpFeeds, type AcpFeed } from './acp.svelte';
import { EMPTY_VIEW, reduce } from './reduce';
import type { AcpEvent, AcpSession } from './types';

const h = vi.hoisted(() => ({ notice: vi.fn(), open: vi.fn(), cancel: vi.fn(), session: vi.fn() }));
vi.mock('../state.svelte', () => ({ app: { api: null, client: null, data: { tasks: [] }, conn: { phase: 'connected' }, notify: () => {}, notice: h.notice, open: h.open } }));

const tab = { key: 'acp:s1', kind: 'acp', arg: 's1' } as never;
const base: AcpSession = { id: 's1', agent: 'goose', name: 'Goose', cwd: '/w', state: 'ready' };
const EVENTS: AcpEvent[] = [
  { seq: 1, t: 'prompt', turn: 1, content: [{ type: 'text', text: 'hello' }] },
  { seq: 2, t: 'turn_end', turn: 1, stopReason: 'error', error: 'sign in', unsent: true },
];

let comp: Record<string, unknown> | null = null;
let feed: AcpFeed;

function open(session: Partial<AcpSession>, events: AcpEvent[] = EVENTS) {
  feed = acpFeed('s1', () => ({ acpEvents: () => new Promise(() => {}), acpSession: h.session, acpCancel: h.cancel }) as never);
  feed.session = { ...base, ...session };
  feed.view = reduce(EMPTY_VIEW, events);
  feed.loaded = true;
  feed.synced = true;
  comp = mount(AcpTab, { target: document.body, props: { tabKey: 'acp:s1', tab, focused: true } });
  flushSync();
}
const box = () => document.querySelector('textarea') as HTMLTextAreaElement;
const type = (v: string) => {
  box().value = v;
  box().dispatchEvent(new Event('input', { bubbles: true }));
  flushSync();
};
const button = (name: string) => [...document.querySelectorAll('button')].find((b) => b.textContent?.trim() === name) as HTMLButtonElement;

beforeEach(() => {
  vi.clearAllMocks();
  h.session.mockImplementation(() => new Promise(() => {}));
  h.cancel.mockResolvedValue({ ok: true, cancelling: false, unsent: 'hello' });
});
afterEach(() => {
  if (comp) {
    type('');
    unmount(comp);
  }
  comp = null;
  document.body.innerHTML = '';
  resetAcpFeeds();
});

describe('a message that could not be sent', () => {
  it('says so and gives the text back to the composer', async () => {
    open({ unsent: 'hello' });
    expect(document.body.textContent).toContain('Your last message has not been sent');
    button('Edit message').click();
    await vi.waitFor(() => expect(box().value).toBe('hello'));
  });

  it('puts it before what is already typed', async () => {
    open({ unsent: 'hello' });
    type('and more');
    button('Edit message').click();
    await vi.waitFor(() => expect(box().value).toBe('hello\nand more'));
  });

  it.each([
    ['while the session is still being read again', () => new Promise(() => {})],
    ['and the session is known again', async () => ({ ...base, unsent: null })],
  ])('keeps the text when the tab is left before the answer comes, %s', async (_, session) => {
    let reply = (_v: unknown) => {};
    h.cancel.mockReturnValue(new Promise((r) => (reply = r)));
    h.session.mockImplementation(session);
    open({ unsent: 'hello' });
    button('Edit message').click();
    await vi.waitFor(() => expect(h.cancel).toHaveBeenCalled());
    await unmount(comp!);
    reply({ ok: true, cancelling: false, unsent: 'hello' });
    await new Promise((r) => setTimeout(r));
    document.body.innerHTML = '';
    open({ unsent: null });
    await vi.waitFor(() => expect(box().value).toBe('hello'));
  });

  it('says why when the agent is there but the message was refused', () => {
    open({ state: 'ready', unsent: 'hello', turnError: 'sign in with your terminal' });
    expect(document.body.textContent).toContain('has not been sent: sign in with your terminal');
    expect(document.body.textContent).not.toContain('goes out as soon as');
  });

  it('says nothing once it was sent', () => {
    open({ unsent: null }, [...EVENTS, { seq: 3, t: 'sent', turn: 1 }]);
    expect(document.body.textContent).not.toContain('has not been sent');
  });
});

describe('a turn that did not finish', () => {
  it('says that a restart cut it and offers to resume', () => {
    open({ state: 'stopped', turnError: 'Overseer restarted' }, [EVENTS[0], { seq: 2, t: 'turn_end', turn: 1, stopReason: 'interrupted', error: 'Overseer restarted' }]);
    expect(document.body.textContent).toContain('this turn was cut short');
    expect(button('Resume')).toBeTruthy();
  });

  it('says why a turn failed once, not again in the bar below', () => {
    const why = 'the agent exited (code 1): out of memory';
    open({ state: 'stopped', error: why, turnError: why }, [EVENTS[0], { seq: 2, t: 'turn_end', turn: 1, stopReason: 'error', error: why }]);
    expect(document.body.textContent!.split(why)).toHaveLength(2);
  });

  it('shows why the agent stopped outside a turn', () => {
    open({ state: 'stopped', error: 'the agent exited (code 1): out of memory' });
    expect(document.body.textContent).toContain('The agent stopped: the agent exited (code 1): out of memory');
  });
});

describe('the conversation', () => {
  it('keeps its last line in view when a banner takes room below it', async () => {
    const seen: [Element, () => void][] = [];
    vi.stubGlobal('ResizeObserver', class {
      constructor(private cb: () => void) {}
      observe(el: Element) { seen.push([el, this.cb]); }
      disconnect() {}
    });
    open({});
    const list = document.querySelector('.list') as HTMLElement;
    Object.defineProperty(list, 'scrollHeight', { value: 900 });
    list.scrollTop = 0;
    seen.find(([el]) => el === list)![1]();
    await vi.waitFor(() => expect(list.scrollTop).toBe(900));
    vi.unstubAllGlobals();
  });
});

describe('the composer', () => {
  it('lets the user type while the agent is not ready', () => {
    open({ state: 'auth_required' });
    expect(box().disabled).toBe(false);
  });

  it('keeps the text when the send is refused', async () => {
    open({}, []);
    feed.send = vi.fn(async () => { throw new Error('Overseer is updating'); });
    box().value = 'precious';
    box().dispatchEvent(new Event('input', { bubbles: true }));
    flushSync();
    box().dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true }));
    await vi.waitFor(() => expect(feed.send).toHaveBeenCalled());
    await Promise.resolve();
    flushSync();
    expect(box().value).toBe('precious');
  });
});
