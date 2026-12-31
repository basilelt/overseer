import { describe, expect, it } from 'vitest';
import { MockDaemon } from '../daemon/mock';
import type { DaemonEvent } from '../types';

const make = () => new MockDaemon({ live: false, delayMs: 0 });
const err = (p: Promise<unknown>) => p.catch((e) => e);

describe('mock /v1/extensions answers like the daemon', () => {
  it('lists the example extension, off and asleep', async () => {
    const [e] = await make().request<Record<string, unknown>[]>('GET', '/v1/extensions');
    expect(e).toMatchObject({ id: 'hello', enabled: false, running: false, runtime: 'native', capabilities: ['notify', 'lines.read', 'events.read'], events: ['workspace.*'], needsApproval: false, newAccess: [] });
  });

  it('refuses everything on a disabled extension with 409', async () => {
    const m = make();
    expect(await err(m.request('POST', '/v1/extensions/hello/commands/greet', {}))).toMatchObject({ status: 409, message: 'extension hello is not enabled' });
    expect(await err(m.request('POST', '/v1/extensions/hello/panels/main/render', {}))).toMatchObject({ status: 409 });
  });

  it('refuses an approval of other access than it asks for', async () => {
    const m = make();
    expect(await err(m.request('POST', '/v1/extensions/hello/enable', { capabilities: ['notify'] }))).toMatchObject({ status: 409, message: 'the access extension hello asks for has changed; review it again' });
    expect(await m.request('POST', '/v1/extensions/hello/enable', { capabilities: ['events.read', 'notify', 'lines.read'] })).toMatchObject({ enabled: true });
  });

  it('404s an unknown extension, command and panel, and 400s a bad id', async () => {
    const m = make();
    await m.request('POST', '/v1/extensions/hello/enable');
    expect(await err(m.request('POST', '/v1/extensions/ghost/enable'))).toMatchObject({ status: 404, message: 'no extension ghost' });
    expect(await err(m.request('POST', '/v1/extensions/hello/commands/nope', {}))).toMatchObject({ status: 404 });
    expect(await err(m.request('POST', '/v1/extensions/hello/panels/nope/render', {}))).toMatchObject({ status: 404 });
    expect(await err(m.request('POST', '/v1/extensions/Bad..id/enable'))).toMatchObject({ status: 400 });
    expect(await err(m.request('POST', '/v1/extensions/hello/panels/main/action', {}))).toMatchObject({ status: 400, message: 'action is required' });
  });

  it('runs a command, notifies and publishes the change', async () => {
    const m = make();
    const seen: DaemonEvent[] = [];
    m.subscribe((e) => seen.push(e));
    await m.request('POST', '/v1/extensions/hello/enable');
    expect(await m.request('POST', '/v1/extensions/hello/commands/greet', {})).toEqual({ result: { greeted: true } });
    expect(seen.map((e) => e.type)).toContain('extension.notice');
    expect(seen.map((e) => e.type)).toContain('extensions.changed');
  });

  it('keeps a note added from the panel', async () => {
    const m = make();
    await m.request('POST', '/v1/extensions/hello/enable');
    const r = await m.request<{ ui: { children: { items?: string[] }[] } }>('POST', '/v1/extensions/hello/panels/main/action', { action: 'add', inputs: { note: 'milk' } });
    expect(r.ui.children[3].items).toEqual(['milk']);
  });

  it('installs from a folder, refuses a missing one and removes', async () => {
    const m = make();
    await m.request('DELETE', '/v1/extensions/hello');
    expect(await m.request('GET', '/v1/extensions')).toEqual([]);
    expect(await err(m.request('POST', '/v1/extensions/install', {}))).toMatchObject({ status: 400, message: 'path is required' });
    expect(await err(m.request('POST', '/v1/extensions/install', { path: '/nowhere' }))).toMatchObject({ status: 404 });
    expect(await m.request('POST', '/v1/extensions/install', { path: '/src/hello' })).toMatchObject({ id: 'hello', enabled: false });
    expect(await err(m.request('DELETE', '/v1/extensions/ghost'))).toMatchObject({ status: 404 });
  });

  it('asks before installing over an extension, and keeps the data of the same folder only', async () => {
    const m = make();
    const install = (body: object) => m.request('POST', '/v1/extensions/install', body);
    const items = async () => {
      await m.request('POST', '/v1/extensions/hello/enable');
      return (await m.request<{ ui: { children: { items?: string[] }[] } }>('POST', '/v1/extensions/hello/panels/main/render', {})).ui.children[3].items;
    };
    await m.request('POST', '/v1/extensions/hello/enable');
    await m.request('POST', '/v1/extensions/hello/panels/main/action', { action: 'add', inputs: { note: 'milk' } });
    expect(await err(install({ path: '/a/hello' }))).toMatchObject({
      status: 409,
      message: 'an extension with the id hello is already installed; confirm to replace it (`overseer ext install --replace`)',
      body: { replaces: { id: 'hello', path: '/a/hello', installed: { name: 'Hello', version: '0.1.0', path: null }, data: true, keepData: true } },
    });
    expect(await m.request('GET', '/v1/extensions')).toMatchObject([{ enabled: true }]);
    await install({ path: '/a/hello', replace: true });
    expect(await items()).toEqual(['milk']);
    expect(await err(install({ path: '/b/hello' }))).toMatchObject({ body: { replaces: { keepData: false } } });
    await install({ path: '/b/hello', replace: true, keepData: true });
    expect(await items()).toEqual(['milk']);
    await install({ path: '/c/hello', replace: true });
    expect(await items()).toEqual([]);
  });

  it('asks again when what was shown changed, as the daemon', async () => {
    const m = make();
    const install = (body: object) => m.request('POST', '/v1/extensions/install', body);
    const shownIn = async (body: object) => ((await err(install(body))) as { body: { replaces: { shown: string } } }).body.replaces.shown;
    const shown = await shownIn({ path: '/a/hello' });
    await install({ path: '/b/hello', replace: true });
    const yes = { path: '/a/hello', replace: true, id: 'hello' };
    expect(await err(install({ ...yes, shown }))).toMatchObject({ status: 409, message: expect.stringContaining('changed since it was shown') });
    await install({ ...yes, shown: await shownIn({ ...yes, shown }) });
    const before = await shownIn({ path: '/b/hello' });
    await install(yes);
    expect(await err(install({ path: '/b/hello', replace: true, id: 'hello', shown: before }))).toMatchObject({ status: 409 });
  });

  it('does not install another extension than the one agreed to', async () => {
    const m = make();
    await m.request('DELETE', '/v1/extensions/hello');
    const install = (id: string) => m.request('POST', '/v1/extensions/install', { path: '/a/hello', replace: true, id });
    expect(await err(install('other'))).toMatchObject({ status: 409, message: '/a/hello now holds the extension hello, not other; install it again' });
    await install('hello');
  });

  it('has no route for extra or missing path segments, as the daemon', async () => {
    const m = make();
    for (const [method, path] of [['POST', '/v1/extensions/hello/panels/main'], ['POST', '/v1/extensions/hello/panels/main/bogus'], ['POST', '/v1/extensions/hello/enable/x'], ['GET', '/v1/extensions/hello/log/x']]) {
      expect(await m.request(method, path, {}).catch((e) => e), `${method} ${path}`).not.toEqual(expect.objectContaining({ ui: expect.anything() }));
    }
    expect(await err(m.request('POST', '/v1/extensions/%ZZ/enable'))).toMatchObject({ status: 400 });
  });

  it('lists and runs the tools of enabled extensions', async () => {
    const m = make();
    expect(await m.request('GET', '/v1/extensions/tools')).toEqual([]);
    await m.request('POST', '/v1/extensions/hello/enable');
    expect(await m.request('GET', '/v1/extensions/tools')).toMatchObject([{ name: 'ext_hello_echo' }]);
    expect(await m.request('POST', '/v1/extensions/hello/tools/echo', { arguments: { text: 'abc' } })).toEqual({ text: 'ABC' });
  });

  it('asks for the action before anything else on a panel action', async () => {
    expect(await err(make().request('POST', '/v1/extensions/hello/panels/main/action', {}))).toMatchObject({ status: 400 });
  });

  it('stops being enabled after disable', async () => {
    const m = make();
    await m.request('POST', '/v1/extensions/hello/enable');
    await m.request('POST', '/v1/extensions/hello/disable');
    expect(await m.request('GET', '/v1/extensions')).toMatchObject([{ enabled: false }]);
  });
});
