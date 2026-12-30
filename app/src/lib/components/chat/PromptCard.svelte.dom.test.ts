import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import PromptCard from './PromptCard.svelte';

const api = vi.hoisted(() => ({ screen: vi.fn(), keys: vi.fn(), notify: vi.fn() }));
vi.mock('../../state.svelte', () => ({ app: { api, notify: api.notify } }));

const rule = '─'.repeat(40);
const prompt = (cmd: string) => ({ text: [rule, ' Bash command', '', `   ${cmd}`, '', ' Do you want to proceed?', ' ❯ 1. Yes', '   2. No', '', ' Esc to cancel'].join('\n'), rows: 40 });

let comp: Record<string, unknown> | null = null;
let props: { lineId: string; agent: string; waiting: boolean; probe?: number; command?: string; onterminal: () => void };

beforeEach(() => {
  vi.useFakeTimers();
  api.screen.mockReset();
  api.keys.mockReset().mockResolvedValue({ sent: 1 });
  api.notify.mockReset();
});
afterEach(() => {
  if (comp) unmount(comp);
  comp = null;
  document.body.innerHTML = '';
  vi.useRealTimers();
});

async function settle() {
  await vi.advanceTimersByTimeAsync(0);
  flushSync();
}
async function open(p: Partial<typeof props> = {}) {
  const p2: typeof props = $state({ lineId: 'a', agent: 'claude', waiting: true, onterminal: () => {}, ...p });
  props = p2;
  comp = mount(PromptCard, { target: document.body, props });
  await settle();
}
const text = () => document.body.textContent ?? '';
const button = (label: string) => [...document.querySelectorAll('button')].find((b) => b.textContent?.includes(label))!;

describe('prompt card', () => {
  it('shows the command with the question and sends the key of the clicked choice', async () => {
    api.screen.mockResolvedValue(prompt('rm -rf build'));
    await open();
    expect(text()).toContain('rm -rf build');
    button('1. Yes').click();
    await settle();
    expect(api.keys).toHaveBeenCalledExactlyOnceWith('a', ['1']);
  });

  it('takes no second answer until the screen was read again', async () => {
    api.screen.mockResolvedValue(prompt('make'));
    await open();
    button('1. Yes').click();
    button('1. Yes').click();
    await settle();
    expect(button('1. Yes').disabled).toBe(true);
    button('1. Yes').click();
    await settle();
    expect(api.keys).toHaveBeenCalledTimes(1);
    api.screen.mockResolvedValue(prompt('make install'));
    await vi.advanceTimersByTimeAsync(500);
    flushSync();
    expect(text()).toContain('make install');
    expect(button('1. Yes').disabled).toBe(false);
  });

  it('reads again when the agent has not drawn yet, then gives the choices back', async () => {
    api.screen.mockResolvedValue(prompt('make'));
    await open();
    button('1. Yes').click();
    await vi.advanceTimersByTimeAsync(500);
    flushSync();
    expect(button('1. Yes').disabled).toBe(true);
    await vi.advanceTimersByTimeAsync(1000);
    flushSync();
    expect(button('1. Yes').disabled).toBe(false);
    expect(api.keys).toHaveBeenCalledTimes(1);
  });

  it('answers a prompt below a line that keeps counting', async () => {
    let n = 0;
    api.screen.mockImplementation(async () => ({ text: `⠋ Thinking ${++n}s\n\nRun make?\n❯ Yes\n  No`, rows: 40 }));
    await open({ agent: 'opencode' });
    button('Yes').click();
    await settle();
    expect(api.keys).toHaveBeenCalledExactlyOnceWith('a', ['enter']);
  });

  it('ignores the reply of the session that was left', async () => {
    let late = (_: unknown) => {};
    api.screen.mockImplementation((id: string) => (id === 'a' ? new Promise((r) => (late = r)) : Promise.resolve(prompt('command-b'))));
    await open();
    props.lineId = 'b';
    flushSync();
    await settle();
    late(prompt('command-a'));
    await settle();
    expect(text()).toContain('command-b');
    expect(text()).not.toContain('command-a');
  });

  it('drops the card of the previous session until the next one is read', async () => {
    api.screen.mockResolvedValueOnce(prompt('command-a')).mockReturnValue(new Promise(() => {}));
    await open();
    expect(text()).toContain('command-a');
    props.lineId = 'b';
    flushSync();
    expect(text()).not.toContain('command-a');
    expect(button('1. Yes')).toBeUndefined();
  });

  it('refreshes instead of answering when the prompt changed', async () => {
    api.screen.mockResolvedValueOnce(prompt('command-one')).mockResolvedValue(prompt('command-two'));
    await open();
    button('1. Yes').click();
    await settle();
    expect(api.keys).not.toHaveBeenCalled();
    expect(text()).toContain('command-two');
    expect(text()).toContain('The prompt changed');
    button('1. Yes').click();
    await settle();
    expect(api.keys).toHaveBeenCalledExactlyOnceWith('a', ['1']);
    await vi.advanceTimersByTimeAsync(500);
    flushSync();
    expect(text()).not.toContain('The prompt changed');
  });

  it('sends nothing when the session changes while the screen is read', async () => {
    let late = (_: unknown) => {};
    api.screen.mockResolvedValueOnce(prompt('command-a')).mockImplementation((id: string) => (id === 'a' ? new Promise((r) => (late = r)) : Promise.resolve(prompt('command-a'))));
    await open();
    button('1. Yes').click();
    flushSync();
    props.lineId = 'b';
    flushSync();
    late(prompt('command-a'));
    await settle();
    expect(api.keys).not.toHaveBeenCalled();
    expect(button('1. Yes').disabled).toBe(false);
  });

  it('sends nothing and says why when the screen cannot be read', async () => {
    api.screen.mockResolvedValueOnce(prompt('x')).mockRejectedValue(new Error('daemon down'));
    await open();
    button('1. Yes').click();
    await settle();
    expect(api.keys).not.toHaveBeenCalled();
    expect(api.notify).toHaveBeenCalled();
    expect(button('1. Yes').disabled).toBe(false);
  });

  it('checks the prompt before Escape too', async () => {
    const form = (q: string) => ({ text: ['☐ Color', '', q, '', '❯ 1. Red', '  2. Blue', '  3. Type something.', rule, '  4. Chat about this', '', 'Esc to cancel'].join('\n') });
    api.screen.mockResolvedValueOnce(form('Which?')).mockResolvedValue(form('Other?'));
    await open();
    button('Cancel').click();
    await settle();
    expect(api.keys).not.toHaveBeenCalled();
    button('Cancel').click();
    await settle();
    expect(api.keys).toHaveBeenCalledExactlyOnceWith('a', ['esc']);
  });

  it('types an answer into the session it was written for', async () => {
    const form = { text: ['☐ Color', '', 'Which?', '', '❯ 1. Red', '  2. Blue', '  3. Type something.', rule, '  4. Chat about this', '', 'Esc to cancel'].join('\n') };
    api.screen.mockResolvedValue(form);
    api.keys.mockImplementationOnce(async () => {
      props.lineId = 'b';
      flushSync();
    });
    await open();
    const box = document.querySelector('textarea')!;
    box.value = 'teal';
    box.dispatchEvent(new Event('input', { bubbles: true }));
    flushSync();
    document.querySelector<HTMLButtonElement>('.field .btn')!.click();
    await settle();
    expect(api.keys.mock.calls).toEqual([['a', ['down', 'down'], 'teal'], ['a', ['enter']]]);
  });

  it('says when the start is off the screen and shows the pending command', async () => {
    api.screen.mockResolvedValue({ text: ['   tail of it', '', ' Do you want to proceed?', ' ❯ 1. Yes', '   2. No'].join('\n'), rows: 5 });
    await open({ command: 'head && tail of it' });
    expect(text()).toContain('The beginning is off the screen');
    expect(text()).toContain('head && tail of it');
  });

  it('shows the whole screen when it holds no choices', async () => {
    api.screen.mockResolvedValue({ text: Array.from({ length: 30 }, (_, i) => `row-${i}.`).join('\n') });
    await open();
    expect(text()).toContain('row-0.');
    expect(text()).toContain('row-29.');
  });
});
