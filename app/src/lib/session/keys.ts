const LINE = 'line:';
const TERM = 'term:';
const GROUP = 'group:';

export const lineKey = (id: string): string => `${LINE}${id}`;
export const termKey = (id: string): string => `${TERM}${id}`;
export const groupKey = (id: string): string => `${GROUP}${id}`;

export const isLineKey = (key: string | null | undefined): boolean => !!key?.startsWith(LINE);
export const isTermKey = (key: string | null | undefined): boolean => !!key?.startsWith(TERM);
export const isGroupKey = (key: string | null | undefined): boolean => !!key?.startsWith(GROUP);

export const lineIdOf = (key: string): string => key.slice(LINE.length);
export const termIdOf = (key: string): string => key.slice(TERM.length);
export const groupIdOf = (key: string): string => key.slice(GROUP.length);
