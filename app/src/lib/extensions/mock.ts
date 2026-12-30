import { DaemonError } from '../daemon/client';
import type { EventType } from '../types';
import type { ExtInfo, UiNode } from './types';

const ID = /^[a-z][a-z0-9-]{0,39}$/;

interface Entry {
  info: ExtInfo;
  granted: string[];
  notes: string[];
}

function hello(): Entry {
  return {
    granted: [],
    notes: [],
    info: {
      id: 'hello',
      name: 'Hello',
      version: '0.1.0',
      description: 'Example extension: a command, a panel, an agent tool and an event counter.',
      runtime: 'native',
      capabilities: ['notify', 'lines.read'],
      commands: [{ id: 'greet', title: 'Say hello' }],
      panels: [{ id: 'main', title: 'Hello panel' }],
      tools: [{ name: 'echo', description: 'Return the given text, upper-cased.' }],
      events: ['workspace.*'],
      enabled: false,
      running: false,
      log: false,
    },
  };
}

export class MockExtensions {
  private list: Entry[] = [hello()];

  constructor(private emit: (type: EventType, data: unknown) => void) {}

  route(method: string, path: string, body: any): unknown {
    if (!path.startsWith('/v1/extensions')) return undefined;
    const segs = path.split('/').slice(3).map(decodeURIComponent);
    if (method === 'GET' && !segs.length) return structuredClone(this.list.map((e) => e.info));
    if (method === 'POST' && segs[0] === 'install' && segs.length === 1) return this.install(body);
    const [id, ...rest] = segs;
    if (!id) return undefined;
    if (!ID.test(id)) throw new DaemonError(400, `invalid extension id ${id}`);
    const e = this.list.find((x) => x.info.id === id);
    if (!e) throw new DaemonError(404, `no extension ${id}`);
    if (method === 'DELETE' && !rest.length) return this.remove(e);
    if (method === 'GET' && rest[0] === 'log') return { log: '' };
    if (method === 'POST' && rest[0] === 'enable') return this.set(e, true);
    if (method === 'POST' && rest[0] === 'disable') return this.set(e, false);
    if (method === 'POST' && rest[0] === 'commands') return this.command(e, rest[1]);
    if (method === 'POST' && rest[0] === 'panels') return this.panel(e, rest[1], rest[2], body);
    return undefined;
  }

  private changed(id: string) {
    this.emit('extensions.changed', { extension: id });
  }

  private install(body: any): ExtInfo {
    const path = body?.path;
    if (typeof path !== 'string' || !path) throw new DaemonError(400, 'path is required');
    if (!path.endsWith('/hello')) throw new DaemonError(404, `${path} does not exist`);
    const fresh = hello();
    this.list = [...this.list.filter((e) => e.info.id !== 'hello'), fresh];
    this.changed('hello');
    return structuredClone(fresh.info);
  }

  private remove(e: Entry) {
    this.list = this.list.filter((x) => x !== e);
    this.changed(e.info.id);
    return { id: e.info.id, removed: true };
  }

  private set(e: Entry, on: boolean): ExtInfo {
    e.info.enabled = on;
    e.info.running = false;
    e.granted = on ? [...(e.info.capabilities ?? [])].sort() : [];
    this.changed(e.info.id);
    return structuredClone(e.info);
  }

  private active(e: Entry) {
    if (!e.info.enabled) throw new DaemonError(409, `extension ${e.info.id} is not enabled`);
    e.info.running = true;
  }

  private command(e: Entry, cmd: string) {
    this.active(e);
    if (!e.info.commands?.some((c) => c.id === cmd)) throw new DaemonError(404, `extension ${e.info.id} has no command ${cmd}`);
    this.emit('extension.notice', { extension: e.info.id, name: e.info.name, title: 'Hello', body: 'Greetings from the example extension' });
    this.changed(e.info.id);
    return { result: { greeted: true } };
  }

  private panel(e: Entry, panel: string, op: string, body: any) {
    this.active(e);
    if (!e.info.panels?.some((p) => p.id === panel)) throw new DaemonError(404, `extension ${e.info.id} has no panel ${panel}`);
    if (op === 'action') {
      if (typeof body?.action !== 'string') throw new DaemonError(400, 'action is required');
      const note = body.inputs?.note;
      if (body.action === 'add' && typeof note === 'string' && note) e.notes.push(note);
    }
    return { ui: this.ui(e) };
  }

  private ui(e: Entry): UiNode {
    return {
      type: 'stack',
      children: [
        { type: 'heading', text: 'Hello' },
        { type: 'text', text: '3 sessions, 0 workspace events seen' },
        { type: 'row', children: [{ type: 'input', name: 'note', placeholder: 'Add a note' }, { type: 'button', label: 'Add', action: 'add' }] },
        { type: 'list', items: [...e.notes] },
      ],
    };
  }
}
