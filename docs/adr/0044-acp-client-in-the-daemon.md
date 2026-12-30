# 0044 ACP sessions: the daemon is the Agent Client Protocol client

Status: accepted

## Context
Overseer drives agents as terminal programs and reads their transcripts. Every new agent needs a transcript parser, hooks and
resume flags. The Agent Client Protocol (ACP, JSON-RPC over stdio, https://agentclientprotocol.com) gives one wire format for
sessions, prompts, tool calls, permissions, plans, modes and session reload, and about 45 agents speak it natively or through
an adapter (official registry: cdn.agentclientprotocol.com/registry/v1/latest/registry.json).

## Decision
- ACP is a second session kind next to terminal sessions, which are unchanged. The daemon spawns the agent, speaks ACP as the
  client and exposes it under `/v1/acp` (`src/acp.rs`); the app renders it in an `acp:` tab.
- The catalog (`src/acp_catalog.rs`) is a data table taken from the official registry. An agent is launched from, in order, the
  `OVERSEER_ACP_<ID>` override, its binary on the daemon PATH, `npx -y <package>`, `uvx <package>`. Nothing found is a 424 with
  an install hint. Agents that exist only as ACP (Goose, Qwen Code, Kimi, Kiro, Cline, ...) are not added to the terminal agent
  table: that table carries per-agent transcript, hook and profile code that ACP makes unnecessary.
- Client capabilities are `fs.readTextFile`, `fs.writeTextFile` and `terminal`, all confined to the session folder: absolute
  paths only, canonicalized so symlinks cannot escape, writes under `.git` refused. Terminals are plain child processes in their
  own process group, killed with the session.
- History is an append-only event log per session (`<state>/acp/<id>/events.jsonl`) and is the source of truth. After a daemon
  restart sessions list as stopped; the next prompt respawns the agent and reloads it with `session/load`, else `session/resume`,
  else `session/new` plus a `notice` event. Replayed history from `session/load` updates state but is not logged twice.
- Permission requests block the agent's request until the user answers over HTTP; cancelling, stopping or an agent exit answers
  them as cancelled. Malformed or oversized lines are reported as `error` events and skipped; an agent exit ends the running turn
  with an error and keeps the session resumable.
- Bounds: 4000 events in memory, 16 MiB per message, 200 stderr lines, 16 live agents. Nothing polls: the app long-polls only the
  focused session.

## Consequences
- Any ACP agent works the day it is added to the table. The cross-agent call feature builds on `Session::prompt` and
  `POST /prompt?wait=true`.
- A custom or unlisted agent can be used through the override variable without a code change.
