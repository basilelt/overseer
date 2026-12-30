import { describe, expect, it } from 'vitest';
import proofRs from '../../../../src/proof.rs?raw';
import actionsRs from '../../../../src/actions.rs?raw';
import agentsRs from '../../../../src/agents.rs?raw';
import filesRs from '../../../../src/files.rs?raw';
import notesRs from '../../../../src/notes.rs?raw';
import quorumRs from '../../../../src/quorum.rs?raw';
import statusRs from '../../../../src/status.rs?raw';
import taskAgentsRs from '../../../../src/task_agents.rs?raw';
import uploadsRs from '../../../../src/uploads.rs?raw';
import wireRs from '../../../../contract/wire.rs?raw';
import commandsRs from '../../../src-tauri/src/commands.rs?raw';
import sshRs from '../../../src-tauri/src/ssh.rs?raw';
import { AGENT_IDS, agentName, FALLBACK_AGENTS } from '../agents';
import { TASK_STATUSES } from '../kanban/task-status';
import { fromOverseer, MAX_REVIEWERS } from '../kanban/quorum';
import { NOTE_MAX, NOTES_MAX } from '../notes';
import { MAX_COUNT, MAX_FILE } from '../proof/validate';
import { TITLE_MAX } from '../tabs/titles';
import { MAX_UPLOAD } from '../uploads';
import { SCRIPT } from '../web/bootstrap';
import * as mux from '../web/mux';
import { AUTO_APPROVE_ARGS, MOCK_AGENTS, MockDaemon } from './mock';

const strings = (src: string) => [...src.matchAll(/"([^"]*)"/g)].map((m) => m[1]);

function capture(src: string, re: RegExp): string {
  const m = src.match(re);
  if (!m) throw new Error(`${re} not found in the Rust source`);
  return m[1];
}

function size(src: string, name: string): number {
  const expr = capture(src, new RegExp(`const ${name}: \\w+ = ([^;]+);`));
  const shift = expr.match(/^(\d+) << (\d+)$/);
  if (shift) return Number(shift[1]) * 2 ** Number(shift[2]);
  return expr.split('*').reduce((n, part) => n * Number(part.trim()), 1);
}

const constants = new Map([...agentsRs.matchAll(/pub const (\w+): &str = "(\w+)";/g)].map((m) => [m[1], m[2]]));
const rustAgents = capture(agentsRs, /pub static AGENTS: &\[Agent\] = &\[([\s\S]*?)\n\];/)
  .split(/\n {4}Agent \{\n/)
  .slice(1)
  .map((block) => {
    const id = capture(block, /\bid: (\w+|"\w+"),/);
    const args = block.match(/auto_approve: Some\(&\[([^\]]*)\]\)/);
    return {
      id: id.startsWith('"') ? id.slice(1, -1) : constants.get(id)!,
      name: capture(block, /\n {8}name: "([^"]+)",/),
      autoApprove: args ? strings(args[1]) : null,
    };
  });

describe('values the app copies from the Rust sources', () => {
  it('knows the agents of the daemon registry by the same names', () => {
    expect([...AGENT_IDS].sort()).toEqual(rustAgents.map((a) => a.id).sort());
    for (const a of rustAgents) expect(agentName([], a.id)).toBe(a.name);
  });

  it('mocks the auto-approve arguments of each agent', () => {
    expect(AUTO_APPROVE_ARGS).toEqual(Object.fromEntries(rustAgents.filter((a) => a.autoApprove).map((a) => [a.id, a.autoApprove])));
  });

  it('offers the effort levels of the daemon', () => {
    const efforts = strings(capture(agentsRs, /pub const EFFORTS: &\[&str\] = &\[([^\]]*)\];/));
    const agy = strings(capture(agentsRs, /pub const AGY_EFFORTS: &\[&str\] = &\[([^\]]*)\];/));
    const claude = (list: typeof MOCK_AGENTS) => list.find((a) => a.id === 'claude')!.efforts;
    expect(claude(FALLBACK_AGENTS)).toEqual(efforts);
    expect(claude(MOCK_AGENTS)).toEqual(efforts);
    expect(MOCK_AGENTS.find((a) => a.id === 'agy')!.efforts).toEqual(agy);
  });

  it('knows the task statuses', () => {
    const block = capture(statusRs, /statuses! \{\n([\s\S]*?)\n\}/);
    expect([...TASK_STATUSES]).toEqual(strings(block));
  });

  it('speaks the mux frames, banner and protocol of the wire contract', async () => {
    const kinds = Object.fromEntries([...wireRs.matchAll(/pub const MUX_(\w+): u8 = (\d+);/g)].map((m) => [m[1], Number(m[2])]));
    const { OPEN, OPEN_OK, OPEN_ERR, DATA, WINDOW, EOF, CLOSE, PING, PONG } = mux;
    expect({ OPEN, OPEN_OK, OPEN_ERR, DATA, WINDOW, EOF, CLOSE, PING, PONG }).toEqual(kinds);
    expect(mux.BANNER).toBe(capture(wireRs, /MUX_BANNER: &\[u8\] = b"([^"]*)";/).replace('\\n', '\n'));
    const version = await new MockDaemon().request<{ protocol: number }>('GET', '/v1/version');
    expect(version.protocol).toBe(Number(capture(wireRs, /pub const PROTOCOL: u32 = (\d+);/)));
  });

  it('greets a host with the lines of the desktop bootstrap', () => {
    const rust = sshRs.replace(/\\"/g, '"');
    const shared = SCRIPT.split('; ').filter((line) => /SB:HELLO|^i=|^read /.test(line));
    expect(shared.length).toBeGreaterThan(0);
    for (const line of shared) expect(rust).toContain(line);
    expect(rust).toContain('SB:ERROR the daemon did not start, see its daemon.log');
  });

  it('uses the size and count limits of the daemon', () => {
    expect(NOTE_MAX).toBe(size(notesRs, 'NOTE_MAX'));
    expect(NOTES_MAX).toBe(size(notesRs, 'NOTES_MAX'));
    expect(TITLE_MAX).toBe(size(actionsRs, 'TITLE_MAX'));
    expect(MAX_UPLOAD).toBe(size(uploadsRs, 'MAX'));
    expect(MAX_UPLOAD).toBe(size(filesRs, 'MAX'));
    expect(MAX_UPLOAD).toBe(size(commandsRs, 'MAX_UPLOAD'));
    expect(MAX_FILE).toBe(size(proofRs, 'MAX_FILE'));
    expect(MAX_COUNT).toBe(size(proofRs, 'MAX_COUNT'));
    expect(quorumRs).toContain(`quorum.reviewers must list 1 or ${MAX_REVIEWERS} agent ids`);
  });

  it('recognises the messages Overseer itself sends', () => {
    for (const prefix of [capture(quorumRs, /const PREFIX: &str = "([^"]+)";/), capture(taskAgentsRs, /"(Overlap: task #)/)]) {
      expect(fromOverseer({ from: null, body: `${prefix}1` })).toBe(true);
    }
  });
});
