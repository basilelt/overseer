export function panelKey(ext: string, panel: string): string {
  return `${ext}/${panel}`;
}

export function parsePanelKey(arg: string | null): { ext: string; panel: string } | null {
  const [ext, panel, ...rest] = (arg ?? '').split('/');
  return ext && panel && !rest.length ? { ext, panel } : null;
}
