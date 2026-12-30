# 0046 Who is calling the daemon

Status: accepted

## Context
The app, the CLI, the board and the agents all talk to the daemon over the same socket. Agents say
which task they are in the request. The daemon should know that itself, so that what an agent does is
always recorded as its own task, and so that the user's controls stay with the user.

## Decision
- **The operating system says who calls.** The daemon asks it for the process at the other end of the
  connection (`SO_PEERCRED`, `LOCAL_PEERPID`, the TCP table on Windows) and follows its parents, its
  session and its process group. When one of them is the root process of a task's terminal or of an ACP
  session, the caller is that task. Everything else is the user.
- **A task gets the routes its tools use**: reads, creating tasks, changing and cancelling its own,
  messages, votes, proof, review answers, proposals, uploads, hooks and extension tools. The daemon
  puts the task's id on the request itself and refuses another one. What only the user chooses on a
  task (its agent, model, quorum) cannot be set. Any other route answers 403 and says to ask the user.
  New routes are therefore for the user until they are added to the list in `src/caller.rs`.
- **Doubt means the user.** A caller the daemon cannot identify is treated as before, so nobody is
  locked out of their own machine.

## Why not a secret per task
A secret needs a place: the environment and arguments are readable by every process of the user, a
file too. It can be lost, it has to reach agents that were already running during an update, and older
apps would not send it. The process tree needs none of that: no client changes, old and new versions
mix in either order, and running agents are recognised right after a hot upgrade.

## Consequences
- This keeps an agent to its own work when it uses the daemon. It is not a sandbox: an agent runs as the same OS user, so it can read the user's files (the board's
  token included), and a process it fully detaches (`setsid`, a service manager, an existing tmux
  server, a container) is no longer below its terminal. Use the agent's own sandbox for that.
- A session the user starts by hand, without a task, is the user.
- A command the user runs from inside a task's agent (`!overseer ...`) counts as the agent.
