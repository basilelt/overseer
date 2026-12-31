# 0046 Pi and Maki as full agents

Status: accepted

## Context
Users asked for Pi (`pi`) and Maki (`maki`) with the support that Claude Code and Codex have. Both
write each session to one JSON-lines file, which gives title, chat, activity and tokens. Neither
says in a file which process shows which session, and neither has an approval mode that Overseer can
rely on.

## Decision
- **Which process shows which session** (`src/bind.rs`, shared): the session its hooks last had on
  screen,
  else the session id in its command line, else the session its Overseer terminal was started with,
  else the last session written in its folder since it started. Nothing is probed when the agent has
  no session.
- **Maki's sessions out of sight**: one Maki goes on with the sessions the user switched away from.
  Its hook says which one is on screen; the others keep their state (working, needs you) but have no
  terminal, get no messages, and are neither closed nor resumed from Overseer.
- **Pi** replaces its command line with its name. Its extension therefore sends the launch options
  too, reduced to the known ones, and they are kept with the hook state for the resume command.
- **Session ids** are chosen by Overseer for both, so a new tab has its line at once. Pi's
  `--session-id` opens or creates; Maki's refuses a session that exists, so a resume uses `--resume`
  once the session file is there.
- **Pi's chat** follows the way from the newest entry to the root of the session tree. **Maki's**
  file is replaced on compaction and rewind: a new file id starts the chat over.
- **Approval**: Pi counts as permissive unless it is started with reading tools only. Maki without
  `--yolo` still edits files of the project, and its settings can allow commands, so it is not an
  agent that can be made to ask. Where an agent has to ask, both are refused; where it has to be
  read-only, both run with a list of reading tools and without the project's own extensions, which
  are code. Maki's list does not cover the tools of MCP servers: it asks before those, unless its
  settings turn asking off (`always_yolo`, a default of `allow`), and then a read-only Maki is
  refused. The install note in Settings says so.
- **Hooks**: Pi gets an extension file that Overseer owns. Maki has a single user `init.lua`, so
  Overseer keeps a marked block at its top, and writes `plugin.toml` (which grants `run` only) when
  there is none. It refuses links (also a linked folder, for both agents), half blocks and a
  `plugin.toml` that is broken or denies `run`.
- **Headless runs**: both hooks say when a run has no terminal UI, and `-p`, `acp` and the like are
  recognised in Maki's command line, so these runs follow the rule of the other headless runs.
- **Cost**: both record what a call cost with their own price list. It is stored next to the tokens
  and used in place of Overseer's prices.
- **ACP**: `maki acp` joins the catalog. The `pi-acp` entry stays; both ACP modes use the session
  ids of the terminal CLI, so a session opened over ACP is not listed twice.

## Consequences
- A Pi started by hand outside Overseer without the extension is found by its folder, and its launch
  options are unknown: resuming it uses Pi's defaults.
- Maki takes no effort at launch and Pi has no auto-approve switch.
- Maki's skills are not slash commands, so the composer lists only its custom commands.
- The formats were read from the sources of Pi 1.12.0 and Maki 0.8.3 and checked with both programs
  against a local model server.
