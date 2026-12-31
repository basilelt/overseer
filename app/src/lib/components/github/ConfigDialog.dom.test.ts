import { flushSync, mount, unmount } from 'svelte';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { DaemonError } from '../../daemon/client';
import { review } from '../../github/ask.svelte';
import type { ConfigAsk } from '../../github/types';
import { app } from '../../state.svelte';
import ConfigDialog from './ConfigDialog.svelte';

const ask = { pr: { repo: 'acme/api', number: 88, url: 'https://x/88', baseRefName: 'main' }, files: ['.claude/settings.json', '.mcp.json'], accept: 'abc', host: 'local', autoApprove: true } as ConfigAsk;
const client = app.client;
let made: ReturnType<typeof mount>;
let request: ReturnType<typeof vi.fn>;

const click = (label: string) => {
  [...document.querySelectorAll('button')].find((b) => b.textContent?.trim() === label)!.click();
  flushSync();
};

beforeEach(() => {
  request = vi.fn();
  app.client = { request } as never;
  review.ask(ask);
  made = mount(ConfigDialog, { target: document.body, props: { ask } });
  flushSync();
});

afterEach(() => {
  unmount(made);
  app.client = client;
  review.clear();
  document.body.innerHTML = '';
  vi.restoreAllMocks();
});

describe('agent files of a pull request', () => {
  it('names the files and starts nothing on Cancel', () => {
    expect([...document.querySelectorAll('li')].map((l) => l.textContent)).toEqual(ask.files);
    click('Cancel');
    expect(review.of(ask.host)).toBeNull();
    expect(request).not.toHaveBeenCalled();
  });

  it('says when the list is every changed file because not everything could be followed', () => {
    expect(document.body.textContent).toContain('The agent loads these files');
    unmount(made);
    made = mount(ConfigDialog, { target: document.body, props: { ask: { ...ask, partial: true } } });
    flushSync();
    expect(document.body.textContent).toContain('could not check everything');
    expect(document.body.textContent).toContain('This pull request may run its own code');
  });

  it('says when a hook runs the tests or build of the project', () => {
    unmount(made);
    made = mount(ConfigDialog, { target: document.body, props: { ask: { ...ask, partial: true, runsProject: true } } });
    flushSync();
    expect(document.body.textContent).toContain('runs its tests or build');
    expect(document.body.textContent).toContain('could not check everything else');
    expect(document.body.textContent).toContain('This pull request may run its own code');
  });

  it('closes on Escape without starting anything', () => {
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', cancelable: true }));
    expect(review.of(ask.host)).toBeNull();
    expect(request).not.toHaveBeenCalled();
  });

  it('ignores the second click of a double click, which may land on the next question', () => {
    const start = [...document.querySelectorAll('button')].find((b) => b.textContent?.trim() === 'Start the review')!;
    start.dispatchEvent(new MouseEvent('click', { bubbles: true, detail: 2 }));
    flushSync();
    expect(review.of(ask.host)).not.toBeNull();
    expect(request).not.toHaveBeenCalled();
  });

  it('starts the review for the head that was shown and reports a failure', async () => {
    const notify = vi.spyOn(app, 'notify').mockImplementation(() => {});
    request.mockRejectedValue(new DaemonError(502, 'no network', { error: 'no network' }));
    click('Start the review');
    expect(review.of(ask.host)).toBeNull();
    expect(request.mock.calls[0][2]).toMatchObject({ acceptConfig: 'abc', autoApprove: true });
    await vi.waitFor(() => expect(notify).toHaveBeenCalledWith('Could not start the review: no network', 'error'));
  });
});
