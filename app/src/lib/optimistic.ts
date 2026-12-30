type Row = { id: string };
type Open<T> = { edits: number; saved: Partial<T>; shown: Partial<T> };

/** Edits shown before the daemon accepted them. A refused one puts back the last saved value of its own fields, and only where its value still shows. */
export class Optimistic<T extends Row> {
  private open = new Map<string, Open<T>>();

  begin(cur: T, change: Partial<T>): { undo: (now: T) => T; accept: (saved: T) => void; end: () => void } {
    const o: Open<T> = this.open.get(cur.id) ?? { edits: 0, saved: {}, shown: {} };
    this.open.set(cur.id, o);
    o.edits++;
    const keys = Object.keys(change) as (keyof T)[];
    for (const k of keys) {
      if (!(k in o.shown) || cur[k] !== o.shown[k]) o.saved[k] = cur[k];
      o.shown[k] = change[k];
    }
    return {
      undo: (now) => {
        const out = { ...now };
        for (const k of keys) if (now[k] === change[k]) out[k] = o.saved[k] as T[keyof T];
        return out;
      },
      accept: (saved) => {
        for (const k of keys) o.saved[k] = saved[k];
      },
      end: () => {
        if (!--o.edits) this.open.delete(cur.id);
      },
    };
  }
}
