import { SshError } from './errors';
import { wrapSignature } from './hostkey';
import { MSG } from './kex';
import type { Transport } from './transport';
import type { SigningKey } from './types';
import { Reader, Writer } from './wire';

const SERVICE = 'ssh-userauth';
const CONNECTION = 'ssh-connection';

export async function authenticate(t: Transport, user: string, key: SigningKey): Promise<void> {
  const sessionId = t.sessionId;
  if (!sessionId) throw new SshError('protocol', 'no session id');
  const acceptReply = t.next();
  acceptReply.catch(() => {});
  await t.send(new Writer().u8(MSG.SERVICE_REQUEST).string(SERVICE).finish());
  const accept = await acceptReply;
  if (accept[0] !== MSG.SERVICE_ACCEPT) throw new SshError('protocol', `unexpected message ${accept[0]} after the service request`);
  const head = (w: Writer) =>
    w
      .string(user)
      .string(CONNECTION)
      .string('publickey')
      .bool(true)
      .string(key.algorithm)
      .string(key.publicKeyBlob);
  const signed = head(new Writer().string(sessionId).u8(MSG.USERAUTH_REQUEST)).finish();
  const signature = await key.sign(signed);
  const request = head(new Writer().u8(MSG.USERAUTH_REQUEST)).string(wrapSignature(key.algorithm, signature)).finish();
  let reply = t.next();
  reply.catch(() => {});
  await t.send(request);
  for (;;) {
    const m = await reply;
    reply = t.next();
    reply.catch(() => {});
    switch (m[0]) {
      case MSG.USERAUTH_SUCCESS:
        t.cancelNext();
        return;
      case MSG.USERAUTH_BANNER:
        continue;
      case MSG.USERAUTH_FAILURE: {
        const methods = new Reader(m.subarray(1)).nameList();
        throw new SshError(
          'auth',
          `Authentication failed: the server did not accept this key for ${user}. Methods the server still accepts: ${methods.join(', ') || 'none'}`,
        );
      }
      default:
        throw new SshError('protocol', `unexpected message ${m[0]} during authentication`);
    }
  }
}
