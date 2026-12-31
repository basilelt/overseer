# Writing Overseer extensions

An extension adds **commands** (command palette), **panels** (a view the extension draws), **agent
tools** (available to every agent through the Overseer MCP server) and can listen to **events**.
It is a program written in Rust (any language works) that Overseer starts when needed and stops
when idle. Design and trade-offs: [ADR 0043](adr/0043-extensions.md).

## Five minutes

```
overseer ext new my-ext        # creates ./my-ext with Cargo.toml, src/main.rs and the manifest
cd my-ext
cargo build --release
overseer ext check             # validates the manifest
overseer ext install .         # copies the manifest and the built program, stays off
overseer ext enable my-ext     # shows the capabilities it was granted
```

On Windows leave `entry` without `.exe` (the scaffold does): Overseer finds `target/release/my-ext.exe` by itself for `check`, `install` and the run.

Then open the command palette: "my-ext: Say hello from my-ext". In the app, Command palette >
**Extensions** does the same as the `overseer ext` commands. A complete example with a command, a
panel, a tool and an event listener is in [`ext/examples/hello`](../ext/examples/hello).

## The manifest

`overseer-extension.json` in the extension folder:

| Field | Meaning |
|-------|---------|
| `id` | 1-40 characters, `a-z 0-9 -`, starts with a letter; the folder name under `~/.overseer/extensions/` |
| `name`, `version`, `description` | shown in the install dialog |
| `api` | extension API version this was written for (`1`); a newer one than the daemon supports is refused |
| `runtime` | `native` (default) or `wasi` |
| `entry` | relative path to the program (`native`) or the `.wasm` module (`wasi`); must stay inside the folder |
| `include` | other relative files or folders to copy at install (assets) |
| `capabilities` | what it may ask the host: `notify`, `lines.read`, `events.read`, `net` (`wasi` only) |
| `commands` | `[{id, title}]` shown in the palette as "Name: title" |
| `panels` | `[{id, title}]` shown under Views as "Name: title" |
| `tools` | `[{name, description, inputSchema}]` served to agents as `ext_<id>_<name>` |
| `events` | event names to receive, exact or with a trailing `*` (`workspace.*`) |

`overseer ext install <folder>` copies the manifest, `entry` and `include` only, so `target/` is
never copied. Installing over an id that is already there asks first, then replaces the extension and
switches it off until it is enabled again. Its data stays when the new version comes from the same
folder; from another folder the data is deleted unless the user keeps it (`--keep-data`). A script
passes `--replace`.

## The protocol

One JSON object per line on stdin (from Overseer) and stdout (to Overseer), JSON-RPC 2.0. Messages
are limited to 1 MiB. Whatever you write to stderr goes to the extension's log
(`overseer ext log <id>`, capped at 256 KiB: the oldest lines go first). Use the SDK and you never see this layer.

Overseer to the extension, requests unless noted:

| Method | Params | Result |
|--------|--------|--------|
| `initialize` | `{api, id, capabilities, dataDir}` | `{api}`; first message, 10 s to answer |
| `command/run` | `{id, args}` | any JSON |
| `panel/render` | `{panel, params}` | a UI tree |
| `panel/action` | `{panel, action, value, inputs}` | a UI tree, or `null` for no change |
| `tool/call` | `{name, arguments}` | any JSON (an object is best for agents) |
| `event` (notification) | `{type, data}` | none |
| `shutdown` (notification) | `{}` | exit; a daemon upgrade sends it, then closes stdin, and gives the extension about 3 s to exit before killing it |

The extension to Overseer, gated by capabilities (a refused call gets error `-32001`). Keep reading
stdin while you send requests: an extension that leaves more than 4 MiB of answers unread is stopped,
and its log says so.

| Method | Capability | Params | Result |
|--------|------------|--------|--------|
| `host/notify` | `notify` | `{title, body?}` | `{}`; a burst of 10, then one every 6 s |
| `host/lines` | `lines.read` | none | the sessions, as `GET /v1/lines`; a burst of 5, then one a second |

Host calls are rate limited per extension with a token bucket; past the limit the call fails with error `-32002` (`rate limit: ... retry in Ns`).

Requests time out after 30 s (agent tools 120 s). Three timeouts in a row stop the extension; it
starts again on the next use. An extension that exits or crashes fails the call in progress and
restarts on the next one; when it fails to start, or dies within 10 seconds without answering a call, twice in a row, Overseer
waits 4 s before the next start, then twice as long each time, up to 64 s (turning it off and on again
starts it at once). After an early crash only events wait: a command, a panel or an agent tool still starts it. Events wait in a queue of 256; an extension that leaves it full for 30 s, with no call in progress, is stopped. **Exit when stdin closes** (the SDK does): that is how Overseer stops you,
including when the daemon itself dies. On Linux Overseer also asks the kernel to kill the process when the daemon is killed (`PR_SET_PDEATHSIG`), puts it in its own process group, and at the next daemon start kills any process left in the pid files under `extension-pids/`; on macOS the closed pipe is the signal, so an extension that blocks forever without reading stdin lives until that next start.

## Panels

A panel answers `panel/render` with a tree of elements; `panel/action` is sent when the user clicks
a button or presses Enter in an input that has an `action`, with the current values of every input
in `inputs`. Elements (all other types are refused, and so is a tree deeper than 12 levels or with
more than 2000 elements):

`stack`, `row` (`children`), `heading`, `text`, `code`, `badge` (`text`), `list` (`items`: strings),
`table` (`columns`, `rows`: strings), `button` (`label`, `action`, `value`), `input` (`name`,
`placeholder`, `value`, `action`), `progress` (`value` 0..1, `label`), `link` (`label`, `url`:
`http` or `https` only).

Text is always shown as text, never as HTML. The SDK has a builder for each (`overseer_ext::ui`).

## Events

List the names you want in `events`. Overseer starts your program when the first matching event
happens and sends `event` notifications; events you did not ask for are never parsed or sent. Event
names and their payloads are the ones of `GET /v1/events` (`line.updated`, `task.created`,
`workspace.created`, ...). Extension events (`extension*`) are never delivered, to avoid loops.

An event carries the data it is about, so events are part of the access the user approves: `line.*`
events need `lines.read`, all others need `events.read`, and a pattern that covers both (`*`) needs
both. List them in `capabilities`. When a manifest does not (it was written before `events.read`
existed), Overseer adds them itself: the approval box and `overseer ext check`, `install` and
`enable` show them together with the event names, and nothing in the extension has to change. An
extension that was enabled without the access its events need is off until the user enables it
again; one without `events` is not affected.

Overseer 0.40 and older refuse a manifest that lists `events.read`. Leave it out if the same folder
has to install there too.

## Agent tools

Each entry of `tools` is offered to agents next to the built-in tools, with your `inputSchema`
(JSON Schema). Agents see `ext_<id>_<name>`; the call reaches your `tool/call`. An error you return
becomes a tool error for the agent.

## Runtimes and security

- **`native`**: your program runs as the user, with the user's files and network, exactly like any
  program the user installs. Its environment is cleared except for `PATH`, `HOME`, `LANG`, `TMPDIR`
  and `OVERSEER_EXT_ID`, `OVERSEER_EXT_DATA` (a folder for its own state, kept until it is removed)
  and `OVERSEER_EXT_API`; no Overseer or agent secret is passed. `net` is refused for native
  extensions because it would promise a limit that does not exist. Install what you trust.
- **`wasi`**: build for `wasm32-wasip1` and give the `.wasm` path as `entry`. Overseer runs it with
  `wasmtime run`: only the data folder is visible (as `/data`), each memory is capped at 256 MiB
  (4 memories at most), the data folder at 1 GiB and 100,000 files (`extensionDataMib` in the daemon's
  `config.json` changes the size; checked at the start and about every 30 seconds while it runs, and past the limit
  the extension is stopped with a message), and
  there is no network unless the manifest asks for `net` and the user allows it. `wasmtime` must be
  on the daemon's `PATH` (the hello example is tested under the real `wasmtime` when it is installed); the error says so when it is not. The SDK targets this too (it only uses
  stdin and stdout).
- Every manifest is validated (identifiers, `entry` and `include` inside the folder after symlinks
  are resolved, size limits, capability names). Extensions stay off after install and only an
  explicit enable with the shown capabilities turns them on. The install and enable endpoints are
  part of the daemon API, which already has full control of the machine, so they add no new power
  for someone who can reach it.

## Cost

No extension installed: no thread, no process, no memory, no request, and a `read_dir` when the
list is asked for. An enabled but unused extension: nothing running. A running one: its process,
four small daemon threads (reader, writer, log, idle timer; plus one shared spawner thread, `ovx-spawn`, created at the first start and kept so that the kernel kills extensions when the daemon dies) and, when it listens to events, one thread
blocked until a matching event arrives. It stops after two idle minutes; an extension that listens to events keeps its process for twice the usual gap between its events (up to 15 times the idle time), so a steady trickle of events does not respawn it each time. These are asserted by
`tests/perf_extensions.rs` and `app/src/lib/perf/extensions-idle.test.ts`.

## Stability

`api` is `1`. Inside a version the protocol and manifest only grow (new optional fields, new
methods, new elements); unknown manifest fields and unknown JSON-RPC notifications are ignored on
both sides, and an unknown request gets `-32601`. A breaking change raises `api` and the daemon keeps
answering the previous version for one release. The `overseer-ext` crate follows the same version.

## Testing your extension

The SDK's `serve(ext, input, output)` runs against in-memory buffers, as in its own tests. For the
real thing, install it into a sandbox with `scripts/qa/sandbox.sh` and call it through the daemon API
or the palette. Look at `tests/extensions.rs` for requests sent byte for byte as the app does.
