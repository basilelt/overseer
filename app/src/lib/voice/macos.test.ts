import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { describe, expect, it } from 'vitest';

const tauri = (f: string) => readFileSync(resolve(__dirname, '../../../src-tauri', f), 'utf8');

describe('what macOS asks for before it lets the app listen', () => {
  it('says why it wants the microphone and speech recognition', () => {
    for (const key of ['NSMicrophoneUsageDescription', 'NSSpeechRecognitionUsageDescription']) expect(tauri('Info.plist')).toMatch(new RegExp(`<key>${key}</key>\\s*<string>.{20,}</string>`));
  });

  it('declares audio input for signed builds with the hardened runtime', () => {
    const file = JSON.parse(tauri('tauri.conf.json')).bundle.macOS.entitlements;
    expect(tauri(file)).toMatch(/<key>com\.apple\.security\.device\.audio-input<\/key>\s*<true\/>/);
  });
});
