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
await test('gives each new direct host with an empty id its own id, like the app does', async () => {
  const before = (await invoke('direct_hosts')).length;
  await invoke('direct_host_save', { host: { id: '', name: 'x' } });
  const all = await invoke('direct_host_save', { host: { id: '', name: 'y' } });
  assert.equal(all.length, before + 2);
  assert.equal(new Set(all.map((h) => h.id)).size, all.length);
  assert.ok(all.every((h) => h.id));
  for (const h of all.filter((h) => h.name === 'x' || h.name === 'y')) await invoke('direct_host_delete', { id: h.id });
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
  assert.deepEqual([...k.hosts], []);
  assert.match(k.fingerprint, /^SHA256:/);
  assert.ok(k.installCommand.includes(k.publicKey));
  assert.ok(!sandbox.__qaLog.includes('unhandled direct_device_key'));
});

await test('rotates the phone device key, keeps the previous keys and forgets them on request', async () => {
  const first = await invoke('direct_device_key');
  assert.equal(first.kind, 'ed25519');
  assert.equal(first.weak, true);
  assert.equal(first.previous.length, 0);
  assert.equal(first.keys.length, 1);
  const ml = await invoke('direct_device_key_new', { kind: 'mldsa44-ed25519' });
  assert.match(ml.publicKey, /^ssh-mldsa44-ed25519 /);
  assert.equal(ml.weak, false);
  assert.deepEqual([...ml.keys.map((k) => k.kind)], ['mldsa44-ed25519', 'rsa-3072']);
  assert.equal(ml.fingerprint, ml.keys[0].fingerprint);
  assert.ok(ml.installCommand.includes(ml.keys[1].publicKey));
  assert.deepEqual([...ml.previous.map((k) => k.fingerprint)], [first.fingerprint]);
  assert.equal((await invoke('direct_device_key')).fingerprint, ml.fingerprint);
  const rsa = await invoke('direct_device_key_new', { kind: 'rsa-3072' });
  assert.equal(rsa.keys.length, 1);
  assert.deepEqual([...rsa.previous.map((k) => k.kind)], ['mldsa44-ed25519', 'rsa-3072']);
  assert.equal((await invoke('direct_device_key_forget_previous')).previous.length, 0);
});
await test('refuses a device key type the daemon does not offer', async () => {
  await assert.rejects(invoke('direct_device_key_new', { kind: 'ecdsa-p256' }), (e) => e === 'unknown key type: ecdsa-p256');
});
await test('sends the device key to saved hosts and removes the old key, with the daemon errors', async () => {
  const host = (id, host, extra = {}) => ({ id, label: host, host, port: 22, user: 'qa', auth: 'key', rememberPassword: false, ...extra });
  for (const old of await invoke('direct_hosts')) await invoke('direct_host_delete', { id: old.id });
  for (const h of [host('a', 'one.lan'), host('b', 'two.lan'), host('c', 'offline.lan'), host('d', 'pw.lan', { auth: 'password' }), host('e', 'reject.lan'), host('f', 'stuck.lan')]) await invoke('direct_host_save', { host: h });
  await invoke('direct_device_key_new', { kind: 'ed25519' });
  await assert.rejects(invoke('direct_device_key_remove_old', { id: 'a' }), (e) => e === 'the new key does not work on qa@one.lan yet: send it first');
  await invoke('direct_device_key_new', { kind: 'mldsa44-ed25519' });
  await assert.rejects(invoke('direct_device_key_send', { id: 'zz' }), (e) => e === 'no saved host zz');
  let k = await invoke('direct_device_key_send', { id: 'a' });
  assert.deepEqual([...k.hosts.find((h) => h.id === 'a').accepted], ['mldsa44-ed25519', 'rsa-3072']);
  k = await invoke('direct_device_key_send', { id: 'b' });
  assert.deepEqual([...k.hosts.find((h) => h.id === 'b').accepted], ['rsa-3072']);
  await assert.rejects(invoke('direct_device_key_send', { id: 'c' }), (e) => e === 'offline.lan is not paired yet: connect to it once from this phone first');
  await assert.rejects(invoke('direct_device_key_send', { id: 'd' }), (e) => e === 'cannot sign in to qa@pw.lan without a prompt: connect to it once, then send the key');
  await assert.rejects(invoke('direct_device_key_send', { id: 'e' }), (e) => e === 'qa@reject.lan did not accept the new key after it was added to ~/.ssh/authorized_keys');
  await invoke('direct_device_key_send', { id: 'f' });
  await assert.rejects(invoke('direct_device_key_remove_old', { id: 'f' }), (e) => e === 'could not remove the old key on qa@stuck.lan: permission denied');
  k = await invoke('direct_device_key_remove_old', { id: 'a' });
  assert.equal(k.hosts.find((h) => h.id === 'a').oldRemoved, true);
  assert.equal(k.hosts.find((h) => h.id === 'b').oldRemoved, false);
  await invoke('direct_device_key_forget_previous');
  await assert.rejects(invoke('direct_device_key_remove_old', { id: 'a' }), (e) => e === 'no previous key to remove');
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
