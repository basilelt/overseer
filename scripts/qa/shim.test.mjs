import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import vm from 'node:vm';
import { fileURLToPath } from 'node:url';
import { dirname, join } from 'node:path';

const here = dirname(fileURLToPath(import.meta.url));
const src = readFileSync(join(here, 'shim.js'), 'utf8');
const table = readFileSync(join(here, '../../app/src/lib/daemon/tauri-commands.ts'), 'utf8');

let failed = 0;
const test = async (name, fn) => {
  try {
    await fn();
    console.log('ok   shim ' + name);
  } catch (e) {
    failed = 1;
    console.log('FAIL shim ' + name + ': ' + (e?.message ?? e));
  }
};

const sandbox = { console: { error() {} }, Uint8Array, ArrayBuffer, TextEncoder, TextDecoder, setTimeout, clearInterval, setInterval, URLSearchParams, location: { search: '' } };
sandbox.window = sandbox;
vm.runInNewContext(src, sandbox);
const invoke = sandbox.__TAURI_INTERNALS__.invoke;
const paste = (name, bytes = new Uint8Array(3)) => invoke('save_paste', bytes, { headers: { 'x-name': encodeURIComponent(name) } }).then((p) => p.replace(/^\/tmp\/overseer-paste\/\d+-/, ''));

const handled = new Set([...src.slice(src.indexOf('const handlers = {'), src.indexOf('window.__TAURI_INTERNALS__ = {')).matchAll(/^    (?:'([^']+)'|(\w+)):/gm)].map((m) => m[1] ?? m[2]));
const nulls = new Set([...src.match(/const NULL_COMMANDS = new Set\(\[([\s\S]*?)\]\);/)[1].matchAll(/'([^']+)'/g)].map((m) => m[1]));
const commands = [...table.matchAll(/= '([^']+)';/g)].map((m) => m[1]).filter((n) => !n.startsWith('plugin:'));

await test('answers or deliberately nulls every command in the frontend table', () => {
  assert.ok(commands.length > 60);
  assert.deepEqual(commands.filter((n) => !handled.has(n) && !nulls.has(n)), []);
});
await test('does not list a handled command as deliberately null', () => {
  assert.deepEqual([...nulls].filter((n) => handled.has(n)), []);
});
await test('does not null a command the frontend no longer has', () => {
  assert.deepEqual([...nulls].filter((n) => !commands.includes(n)), []);
});
await test('keeps the saved direct hosts a phone adds, replaces one by id and deletes it', async () => {
  assert.equal(JSON.stringify(await invoke('direct_hosts')), '[]');
  await invoke('direct_host_save', { host: { id: 'h1', name: 'a' } });
  await invoke('direct_host_save', { host: { id: 'h2', name: 'b' } });
  assert.equal(JSON.stringify(await invoke('direct_host_save', { host: { id: 'h1', name: 'a2' } })), JSON.stringify([{ id: 'h2', name: 'b' }, { id: 'h1', name: 'a2' }]));
  assert.equal(JSON.stringify(await invoke('direct_host_delete', { id: 'h2' })), JSON.stringify([{ id: 'h1', name: 'a2' }]));
  assert.equal(JSON.stringify(await invoke('direct_hosts')), JSON.stringify([{ id: 'h1', name: 'a2' }]));
});
await test('rejects a command it does not know', async () => {
  await assert.rejects(invoke('renamed_command'), /unknown Tauri command renamed_command/);
  assert.ok(sandbox.__qaLog.includes('unhandled renamed_command'));
});
await test('answers null to a command it deliberately nulls and to unknown plugin commands', async () => {
  assert.equal(await invoke('conn_wake'), null);
  assert.equal(await invoke('plugin:other|thing'), null);
});
await test('names pasted files as the shell does', async () => {
  assert.equal(await paste('image.png'), 'image.png');
  assert.equal(await paste('../../etc/passwd'), 'passwd');
  assert.equal(await paste('C:\\x\\shot 1.png'), 'shot_1.png');
  assert.equal(await paste('..'), 'paste.png');
  assert.equal(await paste(''), 'paste.png');
  assert.equal(await paste('a\nb.png'), 'a_b.png');
  assert.equal(await paste('été.png'), 'été.png');
  assert.equal(await paste('x'.repeat(100)), 'x'.repeat(80));
});
await test('decodes a malformed x-name header leniently', async () => {
  const p = await invoke('save_paste', new Uint8Array(1), { headers: { 'x-name': '100%25%zz.png' } });
  assert.ok(p.endsWith('-100__zz.png'));
});
await test('refuses pastes over the limit and non-bytes with the shell messages', async () => {
  await assert.rejects(invoke('save_paste', new Uint8Array((50 << 20) + 1), { headers: {} }), (e) => e === 'larger than the 50 MiB upload limit');
  await assert.rejects(invoke('save_paste', 'text', { headers: {} }), (e) => e === 'expected bytes');
  await assert.rejects(invoke('save_download', 'text', { headers: {} }), (e) => e === 'expected bytes');
});
await test('names downloads like pastes', async () => {
  const p = await invoke('save_download', new Uint8Array(4), { headers: { 'x-name': encodeURIComponent('../a b.txt') } });
  assert.equal(p, '/home/qa/Downloads/a_b.txt');
  assert.deepEqual({ ...sandbox.__qaDownload }, { name: 'a_b.txt', size: 4 });
});

await test('answers the phone device key with a key, a fingerprint and an install command', async () => {
  const k = await invoke('direct_device_key');
  assert.match(k.publicKey, /^ssh-ed25519 /);
  assert.match(k.fingerprint, /^SHA256:/);
  assert.ok(k.installCommand.includes(k.publicKey));
  assert.ok(!sandbox.__qaLog.includes('unhandled direct_device_key'));
});

await test('rotates the phone device key, keeps the previous one and forgets it on request', async () => {
  const first = await invoke('direct_device_key');
  assert.equal(first.kind, 'ed25519');
  assert.equal(first.weak, true);
  assert.equal(first.previous, null);
  const rsa = await invoke('direct_device_key_new', { kind: 'rsa-3072' });
  assert.match(rsa.publicKey, /^ssh-rsa /);
  assert.equal(rsa.weak, false);
  assert.deepEqual({ ...rsa.previous }, { publicKey: first.publicKey, fingerprint: first.fingerprint, kind: 'ed25519' });
  assert.equal((await invoke('direct_device_key')).fingerprint, rsa.fingerprint);
  assert.equal((await invoke('direct_device_key_forget_previous')).previous, null);
});
await test('refuses a device key type the daemon does not offer', async () => {
  await assert.rejects(invoke('direct_device_key_new', { kind: 'ecdsa-p256' }), (e) => e === 'unknown key type: ecdsa-p256');
});

await test('reports a failed connection to a host that is not local when asked with ?qafail', async () => {
  const seen = [];
  const id = sandbox.__TAURI_INTERNALS__.transformCallback((m) => seen.push(m));
  sandbox.location.search = '?qafail=1';
  await invoke('conn_connect', { target: { kind: 'direct', host: 'h', label: 'h' }, onState: { id } });
  sandbox.location.search = '';
  assert.equal(seen.length, 1);
  assert.equal(seen[0].message.phase, 'error');
  assert.match(seen[0].message.error, /connection refused/);
});

process.exit(failed);
