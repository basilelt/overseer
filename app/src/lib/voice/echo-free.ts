import { invoke } from '@tauri-apps/api/core';
import { voiceEchoFree } from '../daemon/tauri-commands';
import { isTauri } from '../platform';

export const APPEAR_MS = 1500;
const LOOK_MS = 100;

let last: Promise<unknown> = Promise.resolve();
/** One at a time: a stop that overtakes the next start would end it. */
const ask = (on: boolean) => {
  const answer = last.then(() => invoke<string | null>(voiceEchoFree, { on })).catch(() => null);
  last = answer;
  return answer;
};

const TRIES = 3;
let tries = 0;
const absent = () => tries >= TRIES;

/** Forgets that this computer has no echo-free microphone. */
export const lookAgain = () => (tries = 0);

export function stopEchoFree() {
  if (isTauri() && !absent()) void ask(false);
}

/** The microphone without what the speakers play that the Linux app sets up while voice listens; null where there is none. */
export async function echoFreeMic(md: MediaDevices): Promise<MediaStream | null> {
  if (absent() || !isTauri() || !md.enumerateDevices) return null;
  const name = await ask(true);
  if (!name) {
    tries = TRIES;
    return null;
  }
  try {
    for (let ms = 0; ms <= APPEAR_MS; ms += LOOK_MS) {
      const mic = (await md.enumerateDevices()).find((d) => d.kind === 'audioinput' && d.label.includes(name));
      if (mic) {
        const stream = await md.getUserMedia({ audio: { deviceId: { exact: mic.deviceId }, channelCount: 1 } });
        tries = 0;
        return stream;
      }
      await new Promise((r) => setTimeout(r, LOOK_MS));
    }
  } catch (e) {
    console.warn('voice: echo-free microphone', e);
  }
  stopEchoFree();
  tries++;
  return null;
}
