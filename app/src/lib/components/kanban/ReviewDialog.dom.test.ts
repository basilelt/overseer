import { flushSync, mount, unmount } from 'svelte';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { app } from '../../state.svelte';
import { MockDaemon } from '../../daemon/mock';
import { deferred } from '../../../test/deferred';
import ReviewDialog from './ReviewDialog.svelte';

let d: MockDaemon;
let view: ReturnType<typeof mount> | null = null;

beforeEach(async () => {
  d = new MockDaemon({ live: false });
  app.client = d;
  await app.connect({ kind: 'local', label: 'x' } as never);
});

afterEach(() => {
  if (view) void unmount(view);
  view = null;
  d.stop();
  app.client = null;
  app.overlayArg = null;
  document.body.replaceChildren();
  vi.restoreAllMocks();
});

const shown = (selector: string) =>
  vi.waitFor(() => {
    flushSync();
    const e = document.querySelector<HTMLElement>(selector);
    expect(e).not.toBeNull();
    return e!;
  }, 10000);

const type = (area: HTMLElement, text: string) => {
  (area as HTMLTextAreaElement).value = text;
  area.dispatchEvent(new Event('input', { bubbles: true }));
  flushSync();
};

async function submitting() {
  const real = MockDaemon.prototype.request.bind(d);
  for (const task of app.data.tasks.filter((t) => t.lineId || t.worktreePath)) {
    const diff = (await real('GET', `/v1/review?task=${task.id}`)) as { worktree: string; files: { path: string }[] };
    if (!diff.files.some((f) => f.path === 'src/term.rs')) continue;
    app.overlayArg = task.id;
    await real('POST', '/v1/review/comments', { worktree: diff.worktree, path: 'src/term.rs', side: 'new', line: 30, body: 'why' });
    break;
  }
  expect(app.overlayArg).toBeTruthy();
  const gate = deferred<void>();
  const answered = vi.fn();
  vi.spyOn(d, 'request').mockImplementation((async (m: string, p: string, b?: unknown) => {
    if (p === '/v1/review/submit') await gate.promise;
    const out = await real(m, p, b);
    if (p === '/v1/review/submit') answered();
    return out;
  }) as never);
  const onclose = vi.fn();
  view = mount(ReviewDialog, { target: document.body, props: { onclose } });
  (await shown('.bar .pending')).click();
  type(await shown('.bar textarea'), 'please fix');
  const reply = await shown('.replyfake');
  document.querySelector<HTMLButtonElement>('.bar .btn.primary')!.click();
  return { gate, onclose, reply, answered };
}

it('closes once the requested changes are sent', async () => {
  const { gate, onclose } = await submitting();
  gate.resolve();
  await vi.waitFor(() => expect(onclose).toHaveBeenCalledTimes(1), 5000);
});

it('stays open with a reply that is still being written', async () => {
  const { gate, onclose, reply, answered } = await submitting();
  reply.click();
  type(await shown('.foot textarea'), 'my reply');
  gate.resolve();
  await vi.waitFor(() => expect(answered).toHaveBeenCalled());
  await vi.waitFor(() => {
    flushSync();
    expect(document.querySelector('.bar textarea')).toBeNull();
  });
  await Promise.resolve();
  expect(onclose).not.toHaveBeenCalled();
  expect(document.querySelector<HTMLTextAreaElement>('.foot textarea')?.value).toBe('my reply');
});
