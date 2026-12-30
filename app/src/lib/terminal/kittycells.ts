export const MARKER = 0x10fffc;

export function blankMarkers(text: string): string {
  return text.replace(/\u{10fffc}/gu, ' ');
}

export function markerKey(cell: { fg_r: number; fg_g: number; fg_b: number }): number {
  return (cell.fg_r << 16) | (cell.fg_g << 8) | cell.fg_b;
}

export function reserve(key: number, cols: number, rows: number, still: boolean, x0: number, pen = '\x1b[39;49m'): string {
  const fg = `\x1b[38;2;${(key >> 16) & 255};${(key >> 8) & 255};${key & 255}m`;
  const mark = String.fromCodePoint(MARKER);
  const home = `\x1b[${x0 + 1}G`;
  let s = fg;
  for (let row = 0; row < rows; row++) {
    s += home;
    for (let col = 0; col < cols; col++) s += `\x1b[48;2;${row};${col >> 8};${col & 255}m${mark}`;
    if (row < rows - 1) s += '\x1b[49m\n';
  }
  s += pen;
  if (still) return `${s}${home}${rows > 1 ? `\x1b[${rows - 1}A` : ''}`;
  return s;
}
