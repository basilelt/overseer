const UNPASTABLE = /\x1b\[20[01]~|[\x00-\x08\x0b\x0c\x0e-\x1f\x7f-\x9f]/g;
const CONTROL = /[\x00-\x1f\x7f-\x9f]/;

export function bracketed(text: string, on: boolean): string {
  const clean = text.replace(UNPASTABLE, '');
  return on && clean ? `\x1b[200~${clean}\x1b[201~` : clean;
}

// A keyboard can commit a whole clipboard entry or a dictated paragraph as typed text.
export function typedText(text: string, on: boolean): string {
  if (text.length < 2 || !CONTROL.test(text)) return text;
  return bracketed(on ? text : text.replace(/\r?\n/g, '\r'), on);
}
