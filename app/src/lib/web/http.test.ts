import { describe, expect, it, vi } from 'vitest';
import { concat, text, utf8 } from './bytes';
import { HttpReader, SseParser, encodeRequest, envelope, openSse, parseHead, request } from './http';
import { Mux } from './mux';
import { FakeProxy, pair, type Handler } from './mock-server';

function link(handler: Handler) {
  const [client, server] = pair();
  const proxy = new FakeProxy(server, handler);
  return { mux: new Mux(client), proxy, client };
}

const flush = () => new Promise((r) => setTimeout(r, 0));

describe('encodeRequest', () => {
  it('writes the head the daemon expects and sets Content-Length for bodies', () => {
    const r = text(encodeRequest('POST', '/v1/terms', [['Content-Type', 'application/json']], '{"a":1}'));
    expect(r).toBe('POST /v1/terms HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: 7\r\n\r\n{"a":1}');
  });

  it('sends an empty body for POST, PUT and PATCH without one but not for GET', () => {
    expect(text(encodeRequest('PUT', '/x'))).toContain('Content-Length: 0');
    expect(text(encodeRequest('GET', '/x'))).not.toContain('Content-Length');
  });
});

describe('parseHead', () => {
  it('reads the status and lower-cases header names', () => {
    const h = parseHead('HTTP/1.1 404 Not Found\r\nContent-Type: a/b\r\nbad line');
    expect(h.status).toBe(404);
    expect(h.headers.get('content-type')).toBe('a/b');
  });

  it('rejects something that is not HTTP', () => {
    expect(() => parseHead('SSH-2.0 hi')).toThrow('bad response');
  });
});

describe('HttpReader', () => {
  function run(chunks: Uint8Array[], eof = true) {
    const body: Uint8Array[] = [];
    let ended = 0;
    const r = new HttpReader(
      () => {},
      (b) => body.push(b),
      () => ended++,
    );
    for (const c of chunks) r.push(c);
    if (eof) r.eof();
    return { body: text(concat(...body)), ended, r };
  }

  it('reads a content-length body split at every byte', () => {
    const raw = utf8('HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello');
    const { body, ended } = run([...raw].map((b) => Uint8Array.of(b)), false);
    expect(body).toBe('hello');
    expect(ended).toBe(1);
  });

  it('reads a chunked body with extensions and a trailer', () => {
    const raw = utf8('HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5;x=1\r\nhello\r\n6\r\n world\r\n0\r\nX-T: 1\r\n\r\n');
    const { body, ended } = run([...raw].map((b) => Uint8Array.of(b)), false);
    expect(body).toBe('hello world');
    expect(ended).toBe(1);
  });

  it('reads until the connection closes when there is no length', () => {
    const { body, ended } = run([utf8('HTTP/1.1 200 OK\r\n\r\nabc'), utf8('def')]);
    expect(body).toBe('abcdef');
    expect(ended).toBe(1);
  });

  it('treats 204 and a zero length as an empty body', () => {
    expect(run([utf8('HTTP/1.1 204 No Content\r\n\r\n')], false).ended).toBe(1);
    expect(run([utf8('HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n')], false).ended).toBe(1);
  });

  it('fails when the connection closes before a sized body is complete', () => {
    expect(() => run([utf8('HTTP/1.1 200 OK\r\nContent-Length: 9\r\n\r\nabc')])).toThrow('closed before');
  });

  it('fails on a bad chunk size and on a head that never ends', () => {
    expect(() => run([utf8('HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nzz\r\n')], false)).toThrow('bad chunk size');
    const r = new HttpReader(() => {}, () => {}, () => {});
    expect(() => r.push(new Uint8Array(70_000))).toThrow('too large');
  });

  it('refuses chunk headers and trailers that never end', () => {
    const r = new HttpReader(() => {}, () => {}, () => {});
    expect(() => r.push(utf8('HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n' + 'a'.repeat(5000)))).toThrow('chunk header too long');
    const t = new HttpReader(() => {}, () => {}, () => {});
    expect(() => t.push(utf8('HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n' + 'a'.repeat(5000)))).toThrow('trailer too long');
  });

  it('ignores bytes after it is done and hands back the rest after an upgrade', () => {
    const { r } = run([utf8('HTTP/1.1 101 Switching\r\nUpgrade: websocket\r\n\r\nWS')], false);
    expect(text(r.rest())).toBe('WS');
    r.push(utf8('more'));
    expect(r.done).toBe(true);
  });
});

describe('request', () => {
  it('sends the request over a daemon stream and returns status, headers and body', async () => {
    const seen: string[] = [];
    const { mux } = link((req) => {
      seen.push(`${req.method} ${req.path} ${text(req.body)}`);
      return { status: 201, headers: { 'Content-Type': 'application/json' }, body: '{"ok":true}' };
    });
    const res = await request(mux, 'POST', '/v1/x', [['Content-Type', 'application/json']], '{"a":1}');
    expect(res.status).toBe(201);
    expect(res.headers.get('content-type')).toBe('application/json');
    expect(text(res.body)).toBe('{"ok":true}');
    expect(seen).toEqual(['POST /v1/x {"a":1}']);
    mux.close();
  });

  it('reads a chunked answer', async () => {
    const { mux } = link(() => ({ body: 'hello chunked world', chunked: true }));
    const res = await request(mux, 'GET', '/v1/x');
    expect(text(res.body)).toBe('hello chunked world');
    mux.close();
  });

  it('rejects when the link dies mid-request', async () => {
    const { mux, client } = link(() => ({ keep: () => {} }));
    const p = request(mux, 'GET', '/v1/x');
    await flush();
    client.onClose!();
    await expect(p).rejects.toThrow();
  });

  it('rejects when the stream cannot be opened', async () => {
    const { mux, proxy } = link(() => undefined);
    proxy.send = () => {};
    mux.close();
    await expect(request(mux, 'GET', '/x')).rejects.toThrow();
  });
});

describe('SseParser', () => {
  it('parses events across chunks, comments, ids and multi-line data', () => {
    const p = new SseParser();
    const a = p.push(utf8(': hi\nid: 4\nevent: line.updated\ndata: {"a"'));
    expect(a).toEqual([]);
    const b = p.push(utf8(':1}\n\ndata: x\ndata: y\n\n\n'));
    expect(b).toEqual([
      { id: '4', event: 'line.updated', data: '{"a":1}' },
      { id: undefined, event: '', data: 'x\ny' },
    ]);
    expect(p.lastId).toBe('4');
  });

  it('keeps a multibyte character split across chunks', () => {
    const p = new SseParser();
    const bytes = utf8('data: é\n\n');
    expect(p.push(bytes.subarray(0, 7))).toEqual([]);
    expect(p.push(bytes.subarray(7))[0].data).toBe('é');
  });

  it('refuses an event that never ends', () => {
    expect(() => new SseParser().push(new Uint8Array(5 * 1024 * 1024).fill(97))).toThrow('event too large');
  });

  it('handles CRLF and fields without a value', () => {
    const p = new SseParser();
    expect(p.push(utf8('event\r\ndata\r\n\r\n'))).toEqual([{ id: undefined, event: '', data: '' }]);
  });
});

describe('envelope', () => {
  it('adds the event name and id when the payload lacks them', () => {
    expect(envelope({ event: 'task.updated', id: '9', data: '{"x":1}' })).toEqual({ x: 1, type: 'task.updated', id: '9' });
  });

  it('keeps the payload type and id', () => {
    expect(envelope({ event: 'a', id: '1', data: '{"type":"b","id":"2"}' })).toEqual({ type: 'b', id: '2' });
  });

  it('drops malformed or non-object payloads', () => {
    expect(envelope({ event: '', data: 'nope' })).toBeNull();
    expect(envelope({ event: '', data: '[1]' })).toBeNull();
    expect(envelope({ event: '', data: '3' })).toBeNull();
  });
});

describe('openSse', () => {
  it('streams events, sends Last-Event-ID and reports a clean end', async () => {
    let seen = new Map<string, string>();
    let push!: (b: string) => void;
    let end!: () => void;
    const { mux } = link((req) => {
      seen = req.headers;
      return {
        keep: (p, e) => {
          push = p;
          end = e;
        },
      };
    });
    const events: Record<string, unknown>[] = [];
    const ends: boolean[] = [];
    await openSse(mux, '41', (e) => events.push(e), (ok) => ends.push(ok));
    await flush();
    expect(seen.get('last-event-id')).toBe('41');
    expect(seen.get('accept')).toBe('text/event-stream');
    push('data: {"type":"x","n":1}\n\n');
    push('data: nope\n\n');
    await flush();
    expect(events).toEqual([{ type: 'x', n: 1 }]);
    end();
    await flush();
    expect(ends).toEqual([true]);
    mux.close();
  });

  it('reports a failed end for a non-200 answer and for a close()', async () => {
    const { mux } = link(() => ({ status: 503, body: '{"error":"x"}' }));
    const ends: boolean[] = [];
    await openSse(mux, undefined, () => {}, (ok) => ends.push(ok));
    await flush();
    expect(ends).toEqual([false]);
    mux.close();

    const second = link(() => ({ keep: (p) => p('data: {"type":"a"}\n\n') }));
    const closed = vi.fn();
    const sse = await openSse(second.mux, undefined, () => {}, closed);
    await flush();
    sse.close();
    expect(closed).toHaveBeenCalledWith(false);
    second.mux.close();
  });
});
