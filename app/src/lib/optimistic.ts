import { deepEqual as same } from './reduce';

type Row = { id: string };
type Edit<T> = { change: Partial<T>; order: number };
type Open<T> = { saved: T; shown: T; edits: Edit<T>[]; accepted: number };

/** Edits shown before the daemon answered: what it last said about a row, with the open edits on top. */
export class Optimistic<T extends Row> {
  private open = new Map<string, Open<T>>();
  private order = 0;

  constructor(
    private rows: () => T[],
    private put: (rows: T[]) => void,
  ) {}

  /** Rows the daemon sent, with the edits it has not answered yet on top. */
  over(rows: T[]): T[] {
    if (!this.open.size) return rows;
    let out = rows;
    for (const [id, o] of this.open) {
      const i = rows.findIndex((r) => r.id === id);
      if (i < 0 || rows[i] === o.shown) continue;
      o.saved = rows[i];
      this.lay(o);
      if (out === rows) out = rows.slice();
      out[i] = o.shown;
    }
    return out;
  }

  /** `send` may report each row the daemon returns on the way, so a later step that fails does not undo an earlier one. */
  async save(id: string, change: Partial<T>, send: (accept: (row: T) => void) => Promise<T>): Promise<T> {
    const row = this.current(id);
    if (!row) return send(() => {});
    const o: Open<T> = this.open.get(id) ?? { saved: row, shown: row, edits: [], accepted: 0 };
    this.open.set(id, o);
    const edit: Edit<T> = { change, order: ++this.order };
    o.edits.push(edit);
    this.show(id, o);
    const accept = (saved: T) => {
      this.current(id);
      if (edit.order < o.accepted) return;
      o.accepted = edit.order;
      o.saved = saved;
    };
    try {
      const saved = await send(accept);
      accept(saved);
      return saved;
    } finally {
      this.current(id);
      o.edits.splice(o.edits.indexOf(edit), 1);
      this.show(id, o);
      if (!o.edits.length) this.open.delete(id);
    }
  }

  private current(id: string): T | undefined {
    const rows = this.rows();
    const seen = this.over(rows);
    if (seen !== rows) this.put(seen);
    return seen.find((r) => r.id === id);
  }

  private lay(o: Open<T>): void {
    const next = o.edits.length ? Object.assign({}, o.saved, ...o.edits.map((e) => e.change)) : o.saved;
    if (!o.edits.length || !same(next, o.shown)) o.shown = next;
  }

  private show(id: string, o: Open<T>): void {
    const before = o.shown;
    this.lay(o);
    if (o.shown !== before) this.put(this.rows().map((r) => (r.id === id ? o.shown : r)));
  }
}
