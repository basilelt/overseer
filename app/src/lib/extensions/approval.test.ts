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
    askApproval(app, 'local');
    askApproval(app, 'local');
    expect(app.notify).toHaveBeenCalledTimes(1);
    const [text, , action] = app.notify.mock.calls[0];
    expect(text).toBe('Extensions off until you approve their access: ONE');
    action.run();
    expect(app.open).toHaveBeenCalledWith('extensions');
    extensions.list = [ext('one', true), ext('two', true)];
    askApproval(app, 'local');
    expect(app.notify.mock.calls[1][0]).toBe('Extensions off until you approve their access: TWO');
    askApproval(app, 'box');
    expect(app.notify.mock.calls[2][0]).toContain('ONE, TWO');
  });

  it('stays quiet when nothing waits', () => {
    const app = { open: vi.fn(), notify: vi.fn() };
    extensions.list = [ext('three', false)];
    askApproval(app, 'local');
    expect(app.notify).not.toHaveBeenCalled();
  });
});
