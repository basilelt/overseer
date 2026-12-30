# 0043 Extensions as lazy out-of-process programs

Status: accepted

## Context
Issue #116 asks for a framework so people can build their own extensions, with the backend kept in
Rust. Overseer must not get slower or heavier for the people who install none: startup, idle
energy, memory, the daemon binary and the frontend bundle budget all stay as they are.

Alternatives looked at:
- **wasmtime inside the daemon with a WIT component interface (Zed's model).** Strong sandbox and a
  typed API, but the runtime adds ten to fifteen megabytes to the daemon and the desktop bundle,
  long builds, and a runtime that has to be linked even when no extension exists. The daemon is a
  small synchronous program with five dependencies.
- **Extensions compiled into the app (Tauri plugins).** Not installable by users and tied to a
  release.
- **An extension host process plus activation events (VS Code).** The shape we follow, with Rust
  programs instead of JavaScript.

## Decision
- An extension is a folder with `overseer-extension.json` and a program that speaks line-delimited
  JSON-RPC 2.0 on stdin/stdout. A small SDK crate (`ext/sdk`, `overseer-ext`) wraps it for Rust;
  any language can implement the protocol.
- The daemon (`src/extensions.rs`) discovers extensions with one `read_dir` when asked, never on a
  timer. It starts an extension's program on first use (a command, a panel, an agent tool, or an
  event it subscribed to) and stops it after two idle minutes. Idle cost is zero threads and zero
  processes; one running extension costs a process and four small threads.
- Contributions are declared in the manifest: commands (palette), panels, agent tools (served by
  `overseer mcp` as `ext_<id>_<tool>`) and event subscriptions (filtered on the event name before
  any parsing). Panels are a closed set of declarative elements validated by the daemon and drawn
  by one lazily loaded Svelte component: no HTML, no iframe, no extra permissions in the webview.
- Access is a list of capabilities (`notify`, `lines.read`, `events.read`, `net`) shown when the user
  enables an extension, with the events it subscribed to. `line.*` events need `lines.read` and all
  others `events.read`; both are derived from `events` when the manifest leaves them out, so API 1
  extensions stay valid and only ask for approval again. The host API is gated by them; a changed list switches the extension off until it is
  approved again.
- Two runtimes. `native` runs the program with the user's rights and is documented as such.
  `wasi` runs a `.wasm` module under the `wasmtime` command line tool when it is on `PATH`, with only
  its data folder mapped, a memory cap and no network unless granted: a sandbox without linking a
  runtime into the daemon.
- Protocol and manifest are versioned by `api` (1). Within a version fields are only added, unknown
  manifest fields are ignored, and the daemon refuses an extension that needs a newer `api`. A
  breaking change bumps `api` and the daemon keeps answering the old one for one release.

## Consequences
- No new dependency in the daemon or the app, and no measurable cost without extensions (tests
  assert no thread, process or request).
- A native extension is not sandboxed. The install dialog says what it asks for; the wasi runtime is
  the answer for code that is not trusted.
- Remote machines work for free: extensions live and run on the host the app is connected to.
