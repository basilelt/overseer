// @vitest-environment happy-dom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import HoldAllDialog from './HoldAllDialog.svelte';
import { setClient } from '../../daemon/client';
import { MockDaemon } from '../../daemon/mock';
import { app } from '../../state.svelte';

describe('closing sessions the daemon no longer knows', () => {
  let mock: MockDaemon;
  let comp: Record<string, unknown> | null = null;
  let onclose: ReturnType<typeof vi.fn>;
  let ids: string[];

  const open = (keys: string[]) => {
    app.broadcastTarget = { kind: 'items', keys };
    app.overlayArg = 'close';
    comp = mount(HoldAllDialog, { target: document.body, props: { onclose } });
    flushSync();
  };
  const rows = () => [...document.querySelectorAll('.rows li label')];
  const has = (id: string) => app.data.lines.some((l) => l.line.id === id);
  const confirm = () => [...document.querySelectorAll('button')].find((b) => b.textContent?.startsWith('Close ')) as HTMLButtonElement;

  beforeEach(async () => {
    mock = new MockDaemon({ live: false, delayMs: 0 });
    setClient(mock);
    await app.init();
    await vi.waitFor(() => expect(app.data.lines.length).toBeGreaterThan(1));
    ids = [];
    for (const i of app.items) {
      if (ids.length === 2 || !i.lineId) continue;
      const plan = await app.api.closePlan(i.lineId);
      if (Object.values(plan.predicates ?? {}).every((c) => c.ok)) ids.push(i.lineId);
    }
    expect(ids).toHaveLength(2);
    onclose = vi.fn();
  });

  afterEach(() => {
    if (comp) unmount(comp);
    comp = null;
    app.broadcastTarget = null;
    app.overlayArg = null;
    vi.restoreAllMocks();
    document.body.innerHTML = '';
  });

  it('removes the row and closes when nothing is left to close', async () => {
    mock.vanish(ids[0], false);
    open([`line:${ids[0]}`]);
    await vi.waitFor(() => expect(onclose).toHaveBeenCalled());
    expect(has(ids[0])).toBe(false);
    expect(document.body.textContent).not.toContain('no line matches');
  });

  it('keeps the other sessions closable', async () => {
    mock.vanish(ids[0], false);
    open([`line:${ids[0]}`, `line:${ids[1]}`]);
    await vi.waitFor(() => expect(has(ids[0])).toBe(false));
    await vi.waitFor(() => expect(rows()).toHaveLength(1));
    expect(has(ids[1])).toBe(true);
    expect(onclose).not.toHaveBeenCalled();
  });

  it('removes a row that vanishes between the check and the close', async () => {
    open([`line:${ids[0]}`]);
    await vi.waitFor(() => expect(confirm().disabled).toBe(false));
    mock.vanish(ids[0], false);
    confirm().click();
    await new Promise((r) => setTimeout(r, 300));
    await vi.waitFor(() => expect(has(ids[0])).toBe(false));
    expect(onclose).toHaveBeenCalled();
  });
});
