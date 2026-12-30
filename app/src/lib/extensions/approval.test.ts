import { afterEach, describe, expect, it, vi } from 'vitest';
import { askApproval } from './approval';
import { extensions } from './extensions.svelte';

const ext = (id: string, needsApproval: boolean) => ({ id, name: id.toUpperCase(), enabled: false, running: false, needsApproval });

describe('askApproval', () => {
  afterEach(() => {
    extensions.list = [];
  });

  it('asks once per extension and opens the dialog', () => {
    const app = { open: vi.fn(), notify: vi.fn() };
    extensions.list = [ext('one', true), ext('off', false)];
    askApproval(app);
    askApproval(app);
    expect(app.notify).toHaveBeenCalledTimes(1);
    const [text, , action] = app.notify.mock.calls[0];
    expect(text).toBe('ONE is off until you approve the access it asks for.');
    action.run();
    expect(app.open).toHaveBeenCalledWith('extensions');
    extensions.list = [ext('one', true), ext('two', true)];
    askApproval(app);
    expect(app.notify.mock.calls[1][0]).toBe('TWO is off until you approve the access it asks for.');
  });

  it('stays quiet when nothing waits', () => {
    const app = { open: vi.fn(), notify: vi.fn() };
    extensions.list = [ext('three', false)];
    askApproval(app);
    expect(app.notify).not.toHaveBeenCalled();
  });
});
