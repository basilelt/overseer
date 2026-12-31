import { DaemonError } from '../daemon/client';
import type { EventType } from '../types';
import type { ExtInfo, UiNode } from './types';

const ID = /^[a-z][a-z0-9-]{0,39}$/;

interface Entry {
  info: ExtInfo;
  granted: string[];
  notes: string[];
  from: string | null;
}

function hello(): Entry {
  return {
    granted: [],
    notes: [],
    from: null,
    info: {
      id: 'hello',
      name: 'Hello',
      version: '0.1.0',
      description: 'Example extension: a command, a panel, an agent tool and an event counter.',
      runtime: 'native',
      capabilities: ['notify', 'lines.read', 'events.read'],
      commands: [{ id: 'greet', title: 'Say hello' }],
      panels: [{ id: 'main', title: 'Hello panel' }],
      tools: [{ name: 'echo', description: 'Return the given text, upper-cased.' }],
      events: ['workspace.*'],
      enabled: false,
      needsApproval: false,
      newAccess: [],
      running: false,
      log: false,
    },
  };
}

export class MockExtensions {
  private list: Entry[] = [hello()];
  private installs = 0;

  constructor(private emit: (type: EventType, data: unknown) => void) {}

  route(method: string, path: string, body: any): unknown {
    if (!path.startsWith('/v1/extensions')) return undefined;
    let segs: string[];
    try {
      segs = path.split('/').slice(3).map(decodeURIComponent);
    } catch {
      throw new DaemonError(400, 'invalid extension id');
    }
    const is = (m: string, ...shape: (string | null)[]) => method === m && segs.length === shape.length && shape.every((x, i) => x === null || segs[i] === x);
    if (is('GET')) return structuredClone(this.list.map((e) => e.info));
    if (is('GET', 'tools')) return this.list.filter((e) => e.info.enabled).flatMap((e) => (e.info.tools ?? []).map((t) => ({ name: `ext_${e.info.id}_${t.name}`, extension: e.info.id, description: `[${e.info.name}] ${t.description}`, inputSchema: { type: 'object', properties: {} } })));
    if (is('POST', 'install')) return this.install(body);
    const id = segs[0];
    if (!id || (segs.length === 1 && method !== 'DELETE')) return undefined;
    if (!ID.test(id)) throw new DaemonError(400, `invalid extension id ${id}`);
    const kind = segs[1];
    const shaped =
      is('DELETE', null) ||
      is('GET', null, 'log') ||
      is('POST', null, 'enable') ||
      is('POST', null, 'disable') ||
      is('POST', null, 'commands', null) ||
      is('POST', null, 'panels', null, 'render') ||
      is('POST', null, 'panels', null, 'action') ||
      is('POST', null, 'tools', null);
    if (!shaped) return undefined;
    if (kind === 'panels' && segs[3] === 'action' && typeof body?.action !== 'string') throw new DaemonError(400, 'action is required');
    const e = this.list.find((x) => x.info.id === id);
    if (kind === 'log') return { log: '' };
    if (!e) throw new DaemonError(404, `no extension ${id}`);
    if (method === 'DELETE') return this.remove(e);
    if (kind === 'enable') {
      const shown = body?.capabilities;
      if (Array.isArray(shown) && [...shown].sort().join() !== [...(e.info.capabilities ?? [])].sort().join()) throw new DaemonError(409, `the access extension ${id} asks for has changed; review it again`);
      return this.set(e, true);
    }
    if (kind === 'disable') return this.set(e, false);
    if (kind === 'commands') return this.command(e, segs[2]);
    if (kind === 'panels') return this.panel(e, segs[2], segs[3], body);
    return this.tool(e, segs[2], body);
  }

  private tool(e: Entry, name: string, body: any) {
    this.active(e);
    if (!e.info.tools?.some((t) => t.name === name)) throw new DaemonError(404, `extension ${e.info.id} has no tool ${name}`);
    return { text: String(body?.arguments?.text ?? '').toUpperCase() };
  }

  private changed(id: string) {
    this.emit('extensions.changed', { extension: id });
  }

  private install(body: any): ExtInfo {
    const path = body?.path;
    if (typeof path !== 'string' || !path) throw new DaemonError(400, 'path is required');
    if (!path.endsWith('/hello')) throw new DaemonError(404, `${path} does not exist`);
    const fresh = { ...hello(), from: path };
    const old = this.list.find((e) => e.info.id === 'hello');
    if (!old && (body.id ?? 'hello') !== 'hello') throw new DaemonError(409, `${path} now holds the extension hello, not ${body.id}; install it again`);
    if (old) {
      const { name, version } = old.info;
      const keepData = old.from === null || old.from === path;
      const data = old.notes.length > 0;
      const shown = JSON.stringify([fresh.info.version, path, version, old.from, data, this.installs]);
      const agreed = body.replace === true && (body.id ?? 'hello') === 'hello';
      if (!agreed || (body.shown !== undefined && body.shown !== shown)) {
        const what = agreed ? 'the extension hello or its folder changed since it was shown' : 'an extension with the id hello is already installed';
        const error = `${what}; confirm to replace it (\`overseer ext install --replace\`)`;
        throw new DaemonError(409, error, { error, replaces: { id: 'hello', name: fresh.info.name, version: fresh.info.version, path, installed: { name, version, path: old.from }, data, keepData, shown } });
      }
      if (body.keepData ?? keepData) fresh.notes = old.notes;
    }
    this.installs += 1;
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
    e.info.needsApproval = false;
    e.info.newAccess = [];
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
        { type: 'row', children: [{ type: 'input', name: 'note', placeholder: 'Add a note', action: 'add' }, { type: 'button', label: 'Add', action: 'add' }] },
        { type: 'list', items: [...e.notes] },
      ],
    };
  }
}
