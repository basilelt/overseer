const open = new Set<string>();

export function progressOpen(lineId: string): boolean {
  return open.has(lineId);
}

export function setProgressOpen(lineId: string, on: boolean): void {
  if (on) open.add(lineId);
  else open.delete(lineId);
}

export function clearProgressOpen(): void {
  open.clear();
}
