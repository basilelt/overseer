import { beforeAll, describe, expect, it, vi } from 'vitest';
import source from 'ghostty-web?raw';
import { patchGhostty } from '../../../vite.config';
import { applyMods } from '../mobile/accessory';
import { attachIme } from './ime';
import { bracketed } from './paste';

type Mod = typeof import('ghostty-web');
type Input = (text: string, on: boolean) => string;

const START = '\x1b[200~';
const END = '\x1b[201~';

let mod: Mod;
let handler: (out: (d: string) => void, on: boolean, field: EventTarget) => { dispose(): void };

beforeAll(async () => {
  mod = (await import(/* @vite-ignore */ `data:text/javascript,${encodeURIComponent(patchGhostty(source))}`)) as Mod;
  const encoder = { createKeyEncoder: () => ({ dispose() {}, free() {}, setOption() {} }) } as never;
  handler = (out, on, field) => new mod.InputHandler(encoder, field as HTMLElement, out, () => {}, undefined, undefined, (m: number) => m === 2004 && on, undefined, field as HTMLElement);
});

const event = (type: string, props: object) => Object.assign(new Event(type, { cancelable: true }), props);

function through(on: boolean, fire: (field: EventTarget) => void): string {
  const out: string[] = [];
  const field = new EventTarget();
  handler((d) => out.push(d), on, field);
  fire(field);
  return out.join('');
}

const native: Input = (text, on) => through(on, (f) => f.dispatchEvent(event('paste', { clipboardData: { getData: () => text } })));
const beforeInputPaste: Input = (text, on) => through(on, (f) => f.dispatchEvent(event('beforeinput', { inputType: 'insertFromPaste', data: text })));
const keyboard: Input = (text, on) => through(on, (f) => f.dispatchEvent(event('beforeinput', { inputType: 'insertText', data: text })));
const composed: Input = (text, on) => through(on, (f) => f.dispatchEvent(event('compositionend', { data: text })));
const fallback: Input = (text, on) => {
  const out: string[] = [];
  const field = new EventTarget();
  attachIme(field, (d) => out.push(d), () => on);
  field.dispatchEvent(event('beforeinput', { inputType: 'insertText', data: text }));
  return out.join('');
};

const pastes: [string, Input][] = [
  ['the paste button', bracketed],
  ['a native paste', native],
  ['a paste from beforeinput', beforeInputPaste],
];
const keyboards: [string, Input][] = [
  ['text typed by a keyboard', keyboard],
  ['a committed composition', composed],
  ['the input fallback', fallback],
];

const DIRTY: [string, string, string][] = [
  ['an end marker', `one${END}two\n`, 'onetwo\n'],
  ['a start marker', `${START}one\ntwo`, 'one\ntwo'],
  ['a marker inside a marker', `a\x1b[20${END}1~b\n`, 'a[201~b\n'],
  ['escape sequences and control characters', 'a\x1b]0;t\x07b\x03\x7f\u009b201~c\n', 'a]0;tb201~c\n'],
];
const CLEAN = ['plain', 'two words ', 'tab\there\nnext\r\nline', 'accents é, 你好, 👩‍👩‍👧', '~/a[200~]b'];

const count = (s: string, part: string) => s.split(part).length - 1;

describe.each([...pastes, ...keyboards])('%s', (_, send) => {
  it.each(DIRTY)('frames text with %s once', (_, text, clean) => {
    expect(send(text, true)).toBe(START + clean + END);
    expect(count(send(text, true), START)).toBe(1);
    expect(count(send(text, true), END)).toBe(1);
  });

  it.each(DIRTY)('drops %s when the program takes no framed paste', (_, text, clean) => {
    expect(send(text, false).replace(/\r/g, '\n')).toBe(clean);
  });

  it('sends nothing for text without any printable character', () => {
    expect(send('\x1b\x07', true)).toBe('');
  });
});

describe.each(pastes)('%s', (_, send) => {
  it.each(CLEAN)('keeps %j as it is', (text) => {
    expect(send(text, false)).toBe(text);
    expect(send(text, true)).toBe(START + text + END);
  });
});

describe.each(keyboards)('%s', (_, send) => {
  it.each(['a', 'hello ', '你好', '\r', '\t', '\x1b', '👩‍👩‍👧'])('sends %j without framing', (text) => {
    expect(send(text, true)).toBe(text);
    expect(send(text, false)).toBe(text);
  });

  it('sends several lines as one paste, or as Enter presses when the program takes none', () => {
    expect(send('one\ntwo', true)).toBe(`${START}one\ntwo${END}`);
    expect(send('one\ntwo', false)).toBe('one\rtwo');
    expect(send('one\r\ntwo', false)).toBe('one\rtwo');
  });
});

describe('Enter pressed while a word is composed', () => {
  it.each([true, false])('sends the word, then Enter (framed paste: %s)', (on) => {
    expect(composed('make\n', on)).toBe('make\r');
    expect(composed('\n', on)).toBe('\r');
  });

  it('keeps several lines in one frame', () => {
    expect(composed('one\ntwo\n', true)).toBe(`${START}one\ntwo\n${END}`);
  });
});

it('keeps the frame of a paste when a sticky modifier is on', () => {
  const mods = { ctrl: 'off', alt: 'once' } as never;
  expect(applyMods(`${START}x${END}`, mods)).toEqual({ send: `${START}x${END}`, mods });
});

it('erases the replaced word before it sends the framed text', () => {
  const send = vi.fn();
  const field = new EventTarget();
  attachIme(field, send, () => true);
  const node = {};
  field.dispatchEvent(event('beforeinput', { inputType: 'insertReplacementText', data: 'a\nb', getTargetRanges: () => [{ startContainer: node, endContainer: node, startOffset: 0, endOffset: 2 }] }));
  expect(send).toHaveBeenCalledExactlyOnceWith(`\x7f\x7f${START}a\nb${END}`);
});
