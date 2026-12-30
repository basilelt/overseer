import { describe, expect, it } from 'vitest';
import { blankMarkers, MARKER, markerKey, reserve } from './kittycells';

const mark = String.fromCodePoint(MARKER);

describe('kittycells', () => {
  it('blanks every marker cell and leaves other text alone', () => {
    expect(blankMarkers(`a${mark}${mark}b\nc`)).toBe('a  b\nc');
    expect(blankMarkers('plain')).toBe('plain');
  });

  it('reserves rows of marker cells and keeps the cursor on the last row unless the image keeps it still', () => {
    const moving = reserve(5, 2, 2, false, 0);
    expect(moving.split(mark)).toHaveLength(5);
    expect(moving).toContain('\n');
    expect(reserve(5, 2, 2, true, 3).endsWith('\x1b[4G\x1b[1A')).toBe(true);
  });

  it('reads the placement key back from the foreground colour', () => {
    expect(markerKey({ fg_r: 1, fg_g: 2, fg_b: 3 })).toBe(0x010203);
  });
});
