import { describe, expect, it } from 'vitest';
import { MOCK_QUESTION, MOCK_SCREEN } from './mock';
import { cardKey, isPickerCommand, parsePicker, parsePrompt, pendingCommand } from './prompt';

describe('prompt card', () => {
  it('maps a Claude Code permission menu to digit keys', () => {
    const p = parsePrompt(MOCK_SCREEN, 'claude')!;
    expect(p.question).toContain('Do you want to proceed?');
    expect(p.options).toEqual([
      { label: '1. Yes', keys: ['1'] },
      { label: "2. Yes, and don't ask again for cargo test commands", keys: ['2'] },
      { label: '3. No, and tell Claude what to do differently', keys: ['3'] },
    ]);
  });

  it('maps an AskUserQuestion form with tabs, descriptions, Type something and Chat about this', () => {
    const p = parsePrompt(MOCK_QUESTION, 'claude')!;
    expect(p.tabs).toEqual([
      { label: 'Epic', done: true, current: false },
      { label: 'Backing svc', done: false, current: true },
      { label: 'Seed', done: false, current: false },
      { label: 'Auth', done: false, current: false },
      { label: 'Submit', done: false, current: false },
    ]);
    expect(p.question).toBe('Where do the backing services of a preview env run?');
    expect(p.cancel).toBe(true);
    expect(p.submit).toBeUndefined();
    expect(p.options.map((o) => o.label)).toEqual(['1. Sidecars in the pod (Recommended)', '2. Shared instances', '3. Shared DB, sidecar rest', '4. Type something.', '5. Chat about this']);
    expect(p.options[0].description).toBe('Each env self-contained, data on the env PVC, seeded from a dump at first start. Simple teardown = delete namespace');
    expect(p.options[2].description).toBe('Shared Postgres with per-env DB copy, MinIO and mailpit as sidecars');
    expect(p.options.map((o) => o.keys)).toEqual([['up', 'up', 'up', 'enter'], ['up', 'up', 'enter'], ['up', 'enter'], [], ['down', 'enter']]);
    expect(p.options[3]).toMatchObject({ input: true });
    expect(p.options[4]).toMatchObject({ chat: true });
    expect(p.options.filter((o) => o.input || o.chat)).toHaveLength(2);
  });

  it('computes moves from the cursor, wherever it is', () => {
    const top = MOCK_QUESTION.replace('❯ 4. Type something.', '  4. Type something.').replace(' 1. Sidecars', '❯ 1. Sidecars');
    const p = parsePrompt(top, 'claude')!;
    expect(p.options[3].keys).toEqual(['down', 'down', 'down']);
    expect(p.options[4].keys).toEqual(['down', 'down', 'down', 'down', 'enter']);
    expect(p.options[0].keys).toEqual(['enter']);
    const chat = MOCK_QUESTION.replace('❯ 4. Type something.', '  4. Type something.').replace(' 5. Chat about this', '❯ 5. Chat about this');
    expect(parsePrompt(chat, 'claude')!.options.map((o) => o.keys)).toEqual([['up', 'up', 'up', 'up', 'enter'], ['up', 'up', 'up', 'enter'], ['up', 'up', 'enter'], ['up'], ['enter']]);
  });

  it('maps a single question without tabs and keeps typed text as the field', () => {
    const screen = ['☐ Color', '', 'Which color?', '', '  1. Red', '  2. Blue', '❯ 3. teal please', '────────', '  4. Chat about this', '', 'Enter to select · ↑/↓ to navigate · Esc to cancel'].join('\n');
    const p = parsePrompt(screen, 'claude')!;
    expect(p.tabs).toBeUndefined();
    expect(p.question).toBe('Which color?');
    expect(p.options[2]).toMatchObject({ label: '3. teal please', input: true, keys: [] });
    expect(p.options[3]).toMatchObject({ chat: true, keys: ['down', 'enter'] });
    expect(parsePrompt(screen.replace('────────\n', ''), 'claude')!.options[3]).toMatchObject({ chat: true });
  });

  it('maps a multi-select question to Space toggles and a Submit row', () => {
    const screen = [
      '←  ☒ Epic  ☒ Backing svc  ☒ Seed  ☐ Auth  ✔ Submit  →',
      '',
      'Which login methods should a preview env accept?',
      '',
      '  1. [✔] SSO',
      '         Through the cluster OIDC proxy',
      '❯ 2. [ ] Password',
      '  3. [ ] Type something',
      '',
      '     Submit',
      '',
      'Enter to select · Tab/Arrow keys to navigate · Esc to cancel',
    ].join('\n');
    const p = parsePrompt(screen, 'claude')!;
    expect(p.tabs!.find((t) => t.current)!.label).toBe('Auth');
    expect(p.options.map((o) => [o.label, o.checked, o.keys])).toEqual([
      ['1. SSO', true, ['up', 'space']],
      ['2. Password', false, ['space']],
      ['3. Type something', false, ['down']],
    ]);
    expect(p.options[0].description).toBe('Through the cluster OIDC proxy');
    expect(p.options[2].input).toBe(true);
    expect(p.submit).toEqual({ label: 'Submit', keys: ['down', 'down', 'enter'] });
  });

  it('maps a real Claude Code multi-select with Submit above Chat about this', () => {
    const screen = [
      '←  ☐ Fruits  ✔ Submit  →',
      '',
      'Which fruits do you like?',
      '',
      '❯ 1. [ ] Apple',
      '         red',
      '  2. [ ] Banana',
      '         yellow',
      '  3. [ ] Type something',
      '     Submit',
      '────────────────────────',
      '  4. Chat about this',
      '',
      'Enter to select · ↑/↓ to navigate · Esc to cancel',
    ].join('\n');
    const p = parsePrompt(screen, 'claude')!;
    expect(p.submit).toEqual({ label: 'Submit', keys: ['down', 'down', 'down', 'enter'] });
    expect(p.options.map((o) => [o.label, o.checked, o.keys])).toEqual([
      ['1. Apple', false, ['space']],
      ['2. Banana', false, ['down', 'space']],
      ['3. Type something', false, ['down', 'down']],
      ['4. Chat about this', undefined, ['down', 'down', 'down', 'down', 'enter']],
    ]);
    expect(p.options[1].description).toBe('yellow');
    expect(p.options[2].input).toBe(true);
    expect(p.options[3].chat).toBe(true);
    const onSubmit = screen.replace('❯ 1. [ ] Apple', '  1. [✔] Apple').replace('     Submit', '❯    Submit');
    const q = parsePrompt(onSubmit, 'claude')!;
    expect(q.submit!.keys).toEqual(['enter']);
    expect(q.options.map((o) => o.keys)).toEqual([['up', 'up', 'up', 'space'], ['up', 'up', 'space'], ['up'], ['down', 'enter']]);
    expect(q.options[0].checked).toBe(true);
  });

  it('counts the Submit row as the cursor when it is focused', () => {
    const screen = ['Pick', '', '  1. [ ] A', '  2. [✔] B', '  3. [ ] Type something', '', '❯    Next'].join('\n');
    const p = parsePrompt(screen, 'claude')!;
    expect(p.submit).toEqual({ label: 'Next', keys: ['enter'] });
    expect(p.options[0].keys).toEqual(['up', 'up', 'up', 'space']);
  });

  it('maps the review step of a multi-question form', () => {
    const screen = [
      '←  ☒ Epic  ☒ Backing svc  ☒ Seed  ☒ Auth  ✔ Submit  →',
      '────────────────────────',
      'Review your answers',
      '',
      ' ● Where do the backing services run?',
      '   → Sidecars in the pod',
      '',
      'Ready to submit your answers?',
      '',
      '❯ 1. Submit answers',
      '  2. Cancel',
    ].join('\n');
    const p = parsePrompt(screen, 'claude')!;
    expect(p.tabs!.map((t) => t.current)).toEqual([false, false, false, false, true]);
    expect(p.question).toBe('Review your answers\n● Where do the backing services run?\n→ Sidecars in the pod\nReady to submit your answers?');
    expect(p.options.map((o) => [o.label, o.keys])).toEqual([
      ['1. Submit answers', ['enter']],
      ['2. Cancel', ['down', 'enter']],
    ]);
  });

  it('maps a Codex approval menu to its shortcut letters', () => {
    const screen = ['Would you like to run the following command?', '', '  $ cargo test', '', '› 1. Yes, proceed (y)', "  2. Yes, and don't ask again for this command (a)", '  3. No, and tell Codex what to do differently (esc)', '', '  Press enter to confirm or esc to cancel'].join('\n');
    const p = parsePrompt(screen, 'codex')!;
    expect(p.options.map((o) => o.keys)).toEqual([['y'], ['a'], ['esc']]);
    expect(p.options[0].label).toBe('1. Yes, proceed');
  });

  it('uses arrows for a numbered Codex menu without shortcuts', () => {
    const screen = ['Select model', '  1. gpt-5', '› 2. gpt-5-codex', '  3. o3'].join('\n');
    expect(parsePrompt(screen, 'codex')!.options.map((o) => o.keys)).toEqual([['up', 'enter'], ['enter'], ['down', 'enter']]);
  });

  it('maps a cursor menu without numbers to arrow moves', () => {
    const screen = ['Pick a theme', '  Dark', '❯ Light', '  Solarized'].join('\n');
    const p = parsePrompt(screen, 'gemini')!;
    expect(p.question).toBe('Pick a theme');
    expect(p.options).toEqual([
      { label: 'Dark', keys: ['up', 'enter'] },
      { label: 'Light', keys: ['enter'] },
      { label: 'Solarized', keys: ['down', 'enter'] },
    ]);
  });

  it('maps letter shortcut prompts', () => {
    const screen = ['Allow command?', '  Yes (y)', '  No (n)'].join('\n');
    expect(parsePrompt(screen, 'codex')).toEqual({ question: 'Allow command?', options: [{ label: 'Yes', keys: ['y'] }, { label: 'No', keys: ['n'] }] });
  });

  it('maps a generic y/n question', () => {
    expect(parsePrompt('Overwrite file? [y/N]', 'other')!.options.map((o) => o.keys)).toEqual([['y', 'enter'], ['n', 'enter']]);
  });

  it('returns null for an idle prompt or plain output', () => {
    expect(parsePrompt('● Done.\n\n────────\n❯ \n────────\n  ? for shortcuts', 'claude')).toBeNull();
    expect(parsePrompt('compiling...\nfinished', 'claude')).toBeNull();
    expect(parsePrompt('', 'claude')).toBeNull();
  });
});

const ADVISOR = [
  '❯ /advisor',
  '',
  '────────────────────────────────────────',
  '  Advisor (experimental)',
  '',
  '  When Claude needs stronger judgment, it escalates to the advisor model for guidance, then resumes.',
  '',
  '  ❯ 1. Fable 5.1 ✔',
  '    2. Opus 5.5',
  '    3. Sonnet 5.5',
  '    4. No advisor',
  '',
  '  Recommended setup: Sonnet as the main model with Opus as the advisor.',
  '',
  '  Learn more: https://claude.com/blog/the-advisor-strategy',
  '',
  '  Enter to confirm · Esc to cancel',
].join('\n');

describe('slash command pickers', () => {
  it('maps the /advisor picker to digit keys', () => {
    const p = parsePicker(ADVISOR, 'claude')!;
    expect(p.question).toContain('advisor model');
    expect(p.options.map((o) => o.label)).toEqual(['1. Fable 5.1 ✔', '2. Opus 5.5', '3. Sonnet 5.5', '4. No advisor']);
    expect(p.options[1].keys).toEqual(['2']);
  });

  it('ignores numbered lists in agent output that no picker shows', () => {
    const reply = ['● Steps:', '  1. Build', '  2. Test', '', '────────', '❯ ', '────────', '  ? for shortcuts'].join('\n');
    expect(parsePrompt(reply, 'claude')).not.toBeNull();
    expect(parsePicker(reply, 'claude')).toBeNull();
    expect(parsePicker(reply.replace('? for shortcuts', 'esc to interrupt'), 'claude')).toBeNull();
  });

  it('probes only for a bare slash command', () => {
    expect(isPickerCommand('/advisor')).toBe(true);
    expect(isPickerCommand(' /model \n')).toBe(true);
    expect(isPickerCommand('/plugin:skill')).toBe(true);
    expect(isPickerCommand('/review 42')).toBe(false);
    expect(isPickerCommand('hello /model')).toBe(false);
    expect(isPickerCommand('/')).toBe(false);
  });
});

describe('the text above the choices', () => {
  const rule = '─'.repeat(60);
  const menu = ['', ' Do you want to proceed?', ' ❯ 1. Yes', '   2. No'];

  it('shows the whole request between the rule and the choices, command included', () => {
    const cmd = Array.from({ length: 60 }, (_, i) => `   step-${i} \\`);
    const p = parsePrompt(['● Earlier reply', '', rule, ' Bash command', '', ...cmd, '   Run every step', ...menu].join('\n'), 'claude', 80)!;
    expect(p.question).toContain('Bash command');
    for (const c of cmd) expect(p.question).toContain(c.trim());
    expect(p.question.endsWith('Do you want to proceed?')).toBe(true);
    expect(p.question).not.toContain('Earlier reply');
    expect(p.cut).toBeUndefined();
    expect(p.options.map((o) => o.keys)).toEqual([['1'], ['2']]);
  });

  it('keeps the relative indentation and does not stop at a rule inside the request', () => {
    const p = parsePrompt([rule, ' Edit file', ' a.py', '╌'.repeat(60), '   if x:', '     ' + '─'.repeat(20), '       y()', '╌'.repeat(60), ...menu].join('\n'), 'claude')!;
    expect(p.question).toBe('Edit file\na.py\n  if x:\n      y()\n\nDo you want to proceed?');
  });

  it('says when the start of the request scrolled off a full screen', () => {
    const lines = [...Array.from({ length: 20 }, (_, i) => `   step-${i}`), ...menu];
    expect(parsePrompt(lines.join('\n'), 'claude', lines.length)!.cut).toBe(true);
    expect(parsePrompt(lines.join('\n'), 'claude', 60)!.cut).toBeUndefined();
  });

  it('starts a Codex request at its question', () => {
    const lines = ['• I will clean up', '  and then test', '', '  Would you like to run the following command?', '', '  $ rm -rf build', '    dist', '', '› 1. Yes, proceed (y)', '  2. No (esc)'];
    expect(parsePrompt(lines.join('\n'), 'codex', lines.length)).toMatchObject({ question: 'Would you like to run the following command?\n\n$ rm -rf build\n  dist' });
    expect(parsePrompt(lines.slice(4).join('\n'), 'codex', 6)!.cut).toBe(true);
  });

  it('keeps the wrapped part of a choice', () => {
    const p = parsePrompt([rule, ' Proceed?', ' ❯ 1. Yes', "   2. Yes, and don't ask again for", '      rm commands in /srv', '   3. No', '', ' Esc to cancel'].join('\n'), 'claude')!;
    expect(p.options.map((o) => o.label)).toEqual(['1. Yes', "2. Yes, and don't ask again for rm commands in /srv", '3. No']);
  });

  it('keeps the lines above a y/n question', () => {
    expect(parsePrompt('Remove these files:\n  a.txt\n  b.txt\nContinue? [y/N]', 'other')).toMatchObject({ question: 'Remove these files:\n  a.txt\n  b.txt\nContinue? [y/N]', open: true });
  });
});

describe('the command an agent is waiting to run', () => {
  const tool = (o: object, kind = 'tool') => ({ id: 'x', seq: 1, rev: 0, at: null, kind, tool: { name: 'Bash', kind: 'bash', label: '', state: 'running', ...o } }) as never;

  it('is the only running command of the last tools', () => {
    expect(pendingCommand([tool({ command: 'old' }), tool({}, 'assistant'), tool({ command: 'done', state: 'done' }), tool({ command: 'make' })])).toBe('make');
    expect(pendingCommand([])).toBe('');
  });

  it('is left out when it is not certain or not whole', () => {
    expect(pendingCommand([tool({ command: 'a' }), tool({ command: 'b' })])).toBe('');
    expect(pendingCommand([tool({ command: 'a' }), tool({})])).toBe('');
    expect(pendingCommand([tool({ command: 'a', truncated: true })])).toBe('');
    expect(pendingCommand([tool({ command: 'é'.repeat(4096) })])).toBe('');
  });
});

describe('request text that looks like something else', () => {
  const rule = '─'.repeat(40);
  const ends = ['', ' Do you want to proceed?', ' ❯ 1. Yes', '   2. No'];
  const permission = (...command: string[]) => parsePrompt([rule, ' Bash command', '', ...command.map((l) => `   ${l}`), ...ends].join('\n'), 'claude', 24)!;

  it('keeps the lines above a tab line or a review heading inside the command', () => {
    for (const odd of ['← x →', '←  ☐ x  →', 'Review your answers', '> y', '• z']) {
      const p = permission('make clean', odd, 'echo hi');
      expect(p.question).toBe(` Bash command\n\n  make clean\n  ${odd}\n  echo hi\n\nDo you want to proceed?`.trim());
      expect(p.tabs).toBeUndefined();
      expect(p.options.map((o) => o.keys)).toEqual([['1'], ['2']]);
    }
  });

  it('keeps pipes at either end of a line', () => {
    expect(permission('cat list \\', '  | xargs -n1 make', 'a |', 'b ||', 'c').question).toContain('  cat list \\\n    | xargs -n1 make\n  a |\n  b ||\n  c');
  });

  it('keeps quoted lines above a y/n question', () => {
    expect(parsePrompt('Run this:\n> make clean\n> echo done\nContinue? [y/N]', 'gemini', 24)!.question).toBe('Run this:\n> make clean\n> echo done\nContinue? [y/N]');
  });

  it('keeps bullets above the question of an agent that prints no turns', () => {
    expect(parsePrompt('Delete these:\n• a\n• b\nContinue? [y/N]', 'aider', 24)!.question).toBe('Delete these:\n• a\n• b\nContinue? [y/N]');
    expect(parsePrompt('Run make:\n● note\nOK?\n❯ Yes\n  No', 'opencode', 24)!.question).toBe('Run make:\n● note\nOK?');
  });

  it('never treats two commands as the same prompt', () => {
    const key = (n: number) => cardKey(permission(`⠿ make ${n}`));
    expect(key(1)).not.toBe(key(2));
    const open = (n: number) => cardKey(parsePrompt(`Run\n⠿ make ${n}s\n❯ Yes\n  No`, 'opencode', 24));
    expect(open(1)).not.toBe(open(2));
    const inline = (n: number) => cardKey(parsePrompt(`log\n\n⠿ Keep files newer than ${n} h? [y/N]`, 'aider', 24));
    expect(inline(1)).not.toBe(inline(9));
  });

  it('spells out characters that would not show', () => {
    expect(parsePrompt('Run?\n❯ Yes\u00ad\n  N\u{e0041}o', 'opencode', 24)!.options.map((o) => o.label)).toEqual(['Yes\\u00ad', 'N\\ue0041o']);
    expect(permission('echo a\u202eb\u200bc').question).toContain('echo a\\u202eb\\u200bc');
  });

  it('says when a Codex request may begin above the screen', () => {
    const reason = ['  Reason: long', '  Allow it because', ...Array.from({ length: 16 }, (_, i) => `  line ${i}`), '', '› 1. Yes', '  2. No'].join('\n');
    expect(parsePrompt(reason, 'codex', 24)!.cut).toBe(true);
  });

  it('compares cards without the counters of a running line, and nothing else', () => {
    const at = (line: string, q = 'Run make 3?') => cardKey(parsePrompt(`My session\n${line}\n\n${q}\n❯ Yes\n  No`, 'opencode', 24));
    expect(at('⠋ Thinking 3s')).toBe(at('⠙ Thinking 4s'));
    expect(at('⠋ Thinking 3s')).not.toBe(at('⠋ Reading 3s'));
    expect(at('⠋ Thinking 3s')).not.toBe(at('⠋ Thinking 3s', 'Run make 4?'));
  });
});
