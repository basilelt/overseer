export const WORKLET_NAME = 'overseer-voice-meter';

export const WORKLET_URL = () => new URL(`${import.meta.env.BASE_URL}voice-worklet.js`, globalThis.document?.baseURI ?? 'http://localhost/').href;
