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
- An agent process speaks to the daemon over pipes and keeps the turn in its own memory, so a running turn cannot move to a new
  daemon the way a terminal does. A hot upgrade therefore waits until no turn runs and no permission is open, refuses new prompts
  with 503 for the moment of the switch, and stops the idle agents. An upgrade
  given up after the wait is announced as `daemon.upgrade_failed`. A turn cut by a crash is closed with `interrupted`.
- A prompt is logged and stored (`pending` in `meta.json`) before the agent gets it, and cleared from there right before it is
  written to the agent; when it cannot be cleared there (full disk), it is not sent. So it is sent at most once: what is still
  pending was never sent, what is not is never sent again. The one exception is an agent that answers a prompt with "sign in
  first" before doing anything: the prompt is pending again and goes out after the sign-in. Without a sign-in method Overseer
  cannot know when that is, so it only goes out when the user resumes the session or sends a message.
- A session that waits for a sign-in does not hold an upgrade back. Its agent is stopped and started again afterwards, also after
  a crash of the daemon, so the request stays visible.
- The state of each session is published as `acp.updated` / `acp.removed` when its row changes (state, needs input, error, title),
  never per token, so every app shows a waiting agent without opening its tab.
- Bounds: 4000 events and 4 MiB per session in memory (64 MiB for all), 1 MiB per page, 16 MiB per message and per log file, 200
  stderr lines, 16 live agents. Nothing polls: the app long-polls only the focused session, with an 80 ms pause while it streams.

## Consequences
- Any ACP agent works the day it is added to the table. The cross-agent call feature builds on `Session::prompt` and
  `POST /prompt?wait=true`.
- A custom or unlisted agent can be used through the override variable without a code change.
