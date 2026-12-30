import { authenticate } from './auth';
import { Connection } from './connection';
import { Transport } from './transport';
import type { RawTransport, SshOptions, SshSession } from './types';

export async function sshConnect(raw: RawTransport, o: SshOptions): Promise<SshSession> {
  const t = new Transport(raw, o.verifyHostKey);
  await t.start();
  try {
    await authenticate(t, o.user, o.key);
  } catch (e) {
    t.disconnect(14, 'no more authentication methods available', e instanceof Error ? e.message : String(e));
    throw e;
  }
  return new Connection(t, o.keepAliveMs);
}
