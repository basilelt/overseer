export const errorText = (e: unknown): string => String((e as Error)?.message ?? e);

export const daemonErrorText = (e: unknown): string => (e as { body?: { error?: string } } | undefined)?.body?.error ?? errorText(e);
