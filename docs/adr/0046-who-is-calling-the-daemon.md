# 0046 Who is calling the daemon

Status: accepted

## Context
The app, the CLI, the board and the agents all talk to the daemon over the same socket. Agents say
which task they are in the request. The daemon should know that itself, so that what an agent does is
always recorded as its own task, and so that the user's controls stay with the user.

## Decision
- **The operating system says who calls.** The daemon asks it for the process at the other end of the
  connection (`SO_PEERCRED`, `LOCAL_PEERPID`, the TCP table on Windows) and follows its parents, its
  session and its process group. When one of them is the root process of a task's terminal, of an ACP
  session or of a command that session runs, the caller is that task or session. An agent resumed by
  hand is its task again (looked up by its line at each request), and the shell it leaves in the tab
  is the user.
- **What the agent detaches is found by its environment.** The daemon starts every task's agent with
  `OVERSEER_TASK_ID`. A caller outside every known process tree that was started with the id of a task
  this daemon knows is that task (Linux and macOS, where the system shows it). It can only take rights
  away, so nothing depends on it being secret. The daemon drops the variable from its own environment,
  so one started from inside an agent does not hand it on.
- **A task gets the routes its tools use**: reads, creating tasks, changing and cancelling its own,
  messages, votes, proof, answering review threads, proposals, uploads and extension tools. The daemon
  puts the task's id on the request itself and refuses another one. Sessions and reviews can be read
  within the agent's own project. What only the user chooses (a task's agent, model, quorum or closing
  it, resolving a review thread) cannot be set, and Merged needs a merged branch. Any other route
  answers 403 and says to ask the user. New routes are therefore for the user until they are added to
  the list in `src/caller.rs`.
- **Commands that act without the daemon follow the same rule**: `overseer close`, `hold`, `resume`,
  `patch`, `open`, `link`, `pin`, `hooks` and `uninstall` refuse to act when they run with a task's
  `OVERSEER_TASK_ID`. Their previews still work.
- **Doubt means the user.** A caller the daemon cannot identify is treated as before, so nobody is
  locked out of their own machine.

## Why not a secret per task
A secret needs a place: the environment and arguments are readable by every process of the user, a
file too. It can be lost, it has to reach agents that were already running during an update, and older
apps would not send it. The process tree needs none of that: no client changes, old and new versions
mix in either order, and running agents are recognised right after a hot upgrade.

## Consequences
- This keeps an agent to its own work when it uses the daemon. It is not a sandbox: an agent runs as
  the same OS user, so it can read and change the user's files (the state folder and the board's token
  included) and clear its own environment.
- These count as the user: a process that left the agent's process tree with a cleaned environment or
  that something else started (a service manager, a container, a `tmux` server the user started), a
  request through the board's address with its token, on Windows any process whose parents ended, and a
  caller that ended before the daemon looked it up. Use the agent's own sandbox for that.
- An agent the user starts in a terminal without a task is the user. An ACP session is always an agent,
  also when the user opened it: it has the same tools as a task.
- A command the user runs from inside a task's agent (`!overseer ...`) counts as the agent.
