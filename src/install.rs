use crate::agents::{self, Hooks};
use crate::hooks;
use crate::http::err;
use crate::legacy;
use crate::sys::OpenOptionsExt;
use crate::util::shell_quote;
use serde_json::{json, Map, Value};
use std::io::Write;
use std::path::{Path, PathBuf};

pub const MARKER: &str = "#overseer-hook";
pub const TMP_EXT: &str = "sb-tmp";
pub const CLAUDE_SETTINGS_FILE: &str = "settings.json";
pub const HOOK_TIMEOUT_SECS: u64 = 5;
pub const SESSION_END_TIMEOUT_SECS: u64 = 3;

pub const fn millis(secs: u64) -> u64 {
    secs * 1000
}

pub fn shim_path() -> PathBuf {
    let name = if cfg!(windows) {
        "overseer.exe"
    } else {
        "overseer"
    };
    crate::paths::bin_dir().join(name)
}

pub fn path_with_shim(path: &str, shim: &Path) -> String {
    let Some(dir) = shim.parent() else {
        return path.to_string();
    };
    let mut dirs: Vec<PathBuf> = std::env::split_paths(path)
        .filter(|d| !d.as_os_str().is_empty())
        .collect();
    if dirs.iter().any(|d| d == dir) {
        return path.to_string();
    }
    dirs.insert(0, dir.to_path_buf());
    std::env::join_paths(dirs)
        .map_or_else(|_| path.to_string(), |p| p.to_string_lossy().into_owned())
}

pub fn ensure_shim(shim: &Path, real: &Path, replace: bool) -> std::io::Result<bool> {
    if real == shim || real.to_string_lossy().ends_with(" (deleted)") {
        return Ok(false);
    }
    if !replace && shim.exists() {
        return Ok(false);
    }
    if std::fs::read_link(shim).is_ok_and(|p| p == real) {
        return Ok(false);
    }
    if let Some(dir) = shim.parent() {
        crate::mkdir_private(dir)?;
    }
    let tmp = shim.with_extension(TMP_EXT);
    let _ = std::fs::remove_file(&tmp);
    link(real, &tmp)?;
    std::fs::rename(&tmp, shim)?;
    Ok(true)
}

#[cfg(unix)]
fn link(real: &Path, at: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(real, at)
}

#[cfg(not(unix))]
fn link(real: &Path, at: &Path) -> std::io::Result<()> {
    std::fs::copy(real, at).map(|_| ())
}

pub fn hook_command(bin: &Path, state_dir: &Path, agent: &str, event: &str) -> String {
    let reply = if agent == agents::CURSOR && event == "beforeSubmitPrompt" {
        r#"'{"continue":true}'"#
    } else {
        "{}"
    };
    format!(
        "OVERSEER_STATE_DIR={} {} hook {agent} {event} \"$PPID\" 2>/dev/null||:;echo {reply};{MARKER}",
        shell_quote(&state_dir.to_string_lossy()),
        shell_quote(&bin.to_string_lossy()),
    )
}

fn ours(h: &Value, marker: &str) -> bool {
    h["command"].as_str().is_some_and(|c| c.contains(marker))
}

fn strip(groups: &mut Vec<Value>, marker: &str) {
    groups.retain(|g| !ours(g, marker));
    for g in groups.iter_mut() {
        if let Some(hs) = g.get_mut("hooks").and_then(Value::as_array_mut) {
            hs.retain(|h| !ours(h, marker));
        }
    }
    groups.retain(|g| {
        g.get("hooks")
            .and_then(Value::as_array)
            .is_none_or(|hs| !hs.is_empty())
    });
}

fn has(entry: &Value, cmd: &str) -> bool {
    entry["command"].as_str() == Some(cmd)
        || entry["hooks"]
            .as_array()
            .is_some_and(|hs| hs.iter().any(|h| h["command"].as_str() == Some(cmd)))
}

fn merge_with(
    existing: &Value,
    events: &[&str],
    command: impl Fn(&str) -> String,
    entry: impl Fn(&str, String) -> Value,
    update: impl Fn(&str, &mut Value),
) -> Value {
    let mut root = match existing {
        Value::Object(_) => existing.clone(),
        _ => json!({}),
    };
    if !root["hooks"].is_object() {
        root["hooks"] = Value::Object(Map::new());
    }
    let hooks = root["hooks"].as_object_mut().expect("object");
    for ev in events {
        let cmd = command(ev);
        let groups = hooks.entry(*ev).or_insert_with(|| json!([]));
        if !groups.is_array() {
            *groups = json!([]);
        }
        let arr = groups.as_array_mut().expect("array");
        if arr.iter().any(|g| has(g, &cmd)) {
            for group in arr.iter_mut().filter(|g| has(g, &cmd)) {
                update(ev, group);
            }
            continue;
        }
        strip(arr, MARKER);
        arr.push(entry(ev, cmd));
    }
    root
}

pub fn merge(existing: &Value, events: &[&str], command: impl Fn(&str) -> String) -> Value {
    merge_groups(existing, events, command, HOOK_TIMEOUT_SECS)
}

pub fn merge_groups(
    existing: &Value,
    events: &[&str],
    command: impl Fn(&str) -> String,
    timeout: u64,
) -> Value {
    merge_groups_with_timeout(existing, events, command, |_| timeout)
}

fn merge_groups_with_timeout(
    existing: &Value,
    events: &[&str],
    command: impl Fn(&str) -> String,
    timeout: impl Fn(&str) -> u64,
) -> Value {
    merge_with(
        existing,
        events,
        command,
        |event, cmd| json!({ "hooks": [{ "type": "command", "command": cmd, "timeout": timeout(event) }] }),
        |event, group| {
            if let Some(hooks) = group.get_mut("hooks").and_then(Value::as_array_mut) {
                for hook in hooks.iter_mut().filter(|hook| ours(hook, MARKER)) {
                    hook["timeout"] = json!(timeout(event));
                }
            }
        },
    )
}

pub fn merge_flat(existing: &Value, events: &[&str], command: impl Fn(&str) -> String) -> Value {
    let mut root = merge_with(
        existing,
        events,
        command,
        |_event, cmd| json!({ "command": cmd }),
        |_event, _group| {},
    );
    if root.get("version").is_none() {
        root["version"] = json!(1);
    }
    root
}

pub fn unmerge(existing: &Value) -> Value {
    unmerge_marker(existing, MARKER)
}

pub fn unmerge_marker(existing: &Value, marker: &str) -> Value {
    let mut root = existing.clone();
    if let Some(hooks) = root.get_mut("hooks").and_then(Value::as_object_mut) {
        let keys: Vec<String> = hooks.keys().cloned().collect();
        for k in keys {
            if let Some(arr) = hooks.get_mut(&k).and_then(Value::as_array_mut) {
                let had = arr.iter().any(|g| {
                    ours(g, marker)
                        || g["hooks"]
                            .as_array()
                            .is_some_and(|hs| hs.iter().any(|h| ours(h, marker)))
                });
                strip(arr, marker);
                if had && arr.is_empty() {
                    hooks.remove(&k);
                }
            }
        }
    }
    root
}

pub(crate) fn commands(v: &Value) -> Vec<String> {
    let entries = v["hooks"]
        .as_object()
        .into_iter()
        .flat_map(|m| m.values())
        .filter_map(Value::as_array)
        .flatten();
    let mut out = vec![];
    for e in entries {
        out.extend(e["command"].as_str().map(str::to_string));
        for h in e["hooks"].as_array().into_iter().flatten() {
            out.extend(h["command"].as_str().map(str::to_string));
        }
    }
    out
}

pub(crate) fn hook_binary(cmd: &str) -> Option<&str> {
    cmd.split_whitespace()
        .find(|w| !w.contains('='))
        .map(|w| w.trim_matches(['\'', '"']))
}

pub fn validate(original: &Value, written: &[u8], expect_ours: &[String]) -> Result<(), String> {
    let v: Value = serde_json::from_slice(written).map_err(|e| format!("invalid JSON: {e}"))?;
    if !v.is_object() || !v["hooks"].is_object() {
        return Err("top level or .hooks is not an object".into());
    }
    let after = commands(&v);
    let orphaned = legacy::orphaned_hooks(original);
    for c in commands(original)
        .into_iter()
        .filter(|c| !c.contains(MARKER) && !(orphaned && c.contains(legacy::HOOK_MARKER)))
    {
        if !after.contains(&c) {
            return Err("an existing hook would be lost".into());
        }
    }
    if let (Some(a), Some(b)) = (original.as_object(), v.as_object()) {
        if a.keys().any(|k| !b.contains_key(k)) {
            return Err("an existing top-level key would be lost".into());
        }
    }
    for c in expect_ours {
        if !after.contains(c) {
            return Err("overseer hook missing after merge".into());
        }
    }
    Ok(())
}

pub fn pretty(v: &Value) -> String {
    let mut s = serde_json::to_string_pretty(v).unwrap_or_default();
    s.push('\n');
    s
}

pub fn diff(path: &Path, before: &str, after: &str, tmp: &Path) -> String {
    if before == after {
        return String::new();
    }
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let tag = format!(
        "sb-diff-{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    );
    let a = tmp.join(format!("{tag}-a"));
    let b = tmp.join(format!("{tag}-b"));
    let put = |p: &Path, text: &str| {
        let _ = std::fs::remove_file(p);
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(p)
            .and_then(|mut f| f.write_all(text.as_bytes()))
            .is_ok()
    };
    let ok = crate::mkdir_private(tmp).is_ok() && put(&a, before) && put(&b, after);
    let label = path.to_string_lossy();
    let out = ok
        .then(|| {
            std::process::Command::new("diff")
                .args(["-u", "--label", &format!("{label} (current)")])
                .args(["--label", &format!("{label} (merged)")])
                .arg(&a)
                .arg(&b)
                .output()
                .ok()
        })
        .flatten()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .filter(|s| !s.is_empty());
    let _ = std::fs::remove_file(&a);
    let _ = std::fs::remove_file(&b);
    out.unwrap_or_else(|| format!("--- current\n{before}+++ merged\n{after}"))
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Format {
    Groups(u64),
    GroupsWithOverrides {
        default: u64,
        overrides: &'static [(&'static str, u64)],
    },
    Flat,
    File,
    /// A marked block at the top of a file of the user, and a second file it needs.
    Block {
        beside: &'static str,
    },
}

pub struct Target {
    pub agent: &'static str,
    pub path: PathBuf,
    pub events: &'static [&'static str],
    pub format: Format,
    pub home: PathBuf,
}

#[derive(Clone, Copy)]
enum Owned {
    CopilotJson,
    VibeToml,
    Plugin,
    MakiLua,
}

enum Root {
    Agent,
    XdgConfig(&'static str),
    Maki,
}

struct Spec {
    agent: &'static str,
    root: Root,
    file: &'static str,
    events: &'static [&'static str],
    format: Format,
    owned: Option<Owned>,
}

const SPECS: &[Spec] = &[
    Spec {
        agent: agents::CLAUDE,
        root: Root::Agent,
        file: CLAUDE_SETTINGS_FILE,
        events: hooks::CLAUDE_EVENTS,
        format: Format::Groups(HOOK_TIMEOUT_SECS),
        owned: None,
    },
    Spec {
        agent: agents::CODEX,
        root: Root::Agent,
        file: "hooks.json",
        events: hooks::CODEX_EVENTS,
        format: Format::GroupsWithOverrides {
            default: HOOK_TIMEOUT_SECS,
            overrides: &[("SessionEnd", SESSION_END_TIMEOUT_SECS)],
        },
        owned: None,
    },
    Spec {
        agent: agents::GEMINI,
        root: Root::Agent,
        file: "settings.json",
        events: hooks::GEMINI_EVENTS,
        format: Format::Groups(millis(HOOK_TIMEOUT_SECS)),
        owned: None,
    },
    Spec {
        agent: agents::COPILOT,
        root: Root::Agent,
        file: "hooks/overseer.json",
        events: hooks::COPILOT_EVENTS,
        format: Format::File,
        owned: Some(Owned::CopilotJson),
    },
    Spec {
        agent: agents::VIBE,
        root: Root::Agent,
        file: "hooks.toml",
        events: hooks::VIBE_EVENTS,
        format: Format::File,
        owned: Some(Owned::VibeToml),
    },
    Spec {
        agent: agents::CURSOR,
        root: Root::Agent,
        file: "hooks.json",
        events: hooks::CURSOR_EVENTS,
        format: Format::Flat,
        owned: None,
    },
    Spec {
        agent: agents::OPENCODE,
        root: Root::XdgConfig("opencode"),
        file: "plugins/overseer.js",
        events: &[],
        format: Format::File,
        owned: Some(Owned::Plugin),
    },
    Spec {
        agent: agents::AMP,
        root: Root::XdgConfig("amp"),
        file: "plugins/overseer.js",
        events: &[],
        format: Format::File,
        owned: Some(Owned::Plugin),
    },
    Spec {
        agent: agents::PI,
        root: Root::Agent,
        file: "extensions/overseer.js",
        events: &[],
        format: Format::File,
        owned: Some(Owned::Plugin),
    },
    Spec {
        agent: agents::MAKI,
        root: Root::Maki,
        file: "init.lua",
        events: &[],
        format: Format::Block {
            beside: "plugin.toml",
        },
        owned: Some(Owned::MakiLua),
    },
];

pub fn hook_file(agent: &str) -> Option<(&'static str, &'static [&'static str])> {
    SPECS
        .iter()
        .find(|s| s.agent == agent)
        .map(|s| (s.file, s.events))
}

pub fn targets() -> Vec<Target> {
    let config = crate::env_dir("XDG_CONFIG_HOME", ".config");
    SPECS
        .iter()
        .map(|s| {
            let home = match s.root {
                Root::Agent => crate::agents::config_dir(s.agent),
                Root::XdgConfig(dir) => config.join(dir),
                Root::Maki => crate::maki::config_dir(),
            };
            Target {
                agent: s.agent,
                path: home.join(s.file),
                events: s.events,
                format: s.format,
                home,
            }
        })
        .collect()
}

pub fn available(t: &Target, cli: bool) -> bool {
    cli || (!crate::agents::get(t.agent).is_some_and(|a| a.hooks_need_cli) && t.home.is_dir())
}

pub fn mechanism(agent: &str) -> &'static str {
    match crate::agents::get(agent).map(|a| a.hooks) {
        Some(Hooks::Native) => "hooks",
        Some(Hooks::Plugin) => "plugin",
        Some(Hooks::Polling) | None => "polling",
    }
}

pub fn note(agent: &str) -> Option<&'static str> {
    const POLLING: &str = "No hook API: finished turns come from terminal activity.";
    match crate::agents::get(agent) {
        Some(a) => a
            .hook_note
            .or_else(|| (a.coding() && a.hooks == Hooks::Polling).then_some(POLLING)),
        None => Some(POLLING),
    }
}

fn js_str(p: &Path) -> String {
    Value::String(p.to_string_lossy().into_owned()).to_string()
}

const JS_IMPORT: &str = r##"import { spawn } from "node:child_process";
"##;

const JS_SEND: &str = r##"function send(event, session) {
  try {
    const child = spawn(BIN, ["hook", AGENT, event, String(process.pid)], {
      env: { ...process.env, OVERSEER_STATE_DIR: STATE },
      stdio: ["pipe", "ignore", "ignore"],
      detached: true,
    });
    child.on("error", () => {});
    child.stdin.on("error", () => {});
    child.stdin.end(JSON.stringify({ session_id: session || "", cwd: process.cwd() }));
    child.unref();
  } catch {}
}
"##;

const OPENCODE_EVENTS: &str = r#"
export const Overseer = async () => ({
  event: async ({ event }) => {
    const p = event?.properties ?? event?.data ?? {};
    switch (event?.type) {
      case "session.created":
        return send("SessionStart", p.info?.id ?? p.sessionID);
      case "session.status":
        if (p.status?.type === "busy") send("UserPromptSubmit", p.sessionID);
        if (p.status?.type === "idle") send("Stop", p.sessionID);
        return;
      case "session.idle":
        return send("Stop", p.sessionID);
      case "session.error":
        return send("StopFailure", p.sessionID);
      case "permission.asked":
      case "permission.updated":
        return send("PermissionRequest", p.sessionID);
      case "permission.replied":
        return send("UserPromptSubmit", p.sessionID);
    }
  },
});
"#;

const AMP_EVENTS: &str = r#"
export default function (amp) {
  amp.on("session.start", (e) => send("SessionStart", e?.thread?.id));
  amp.on("agent.start", (e) => send("UserPromptSubmit", e?.thread?.id));
  amp.on("agent.end", (e) => send("Stop", e?.thread?.id));
}
"#;

// Pi replaces its own command line: only its extension can still tell what it was started with.
const PI_SEND: (&str, &str) = (
    "cwd: process.cwd() }",
    "cwd: process.cwd(), argv: process.argv.slice(2) }",
);

const PI_EVENTS: &str = r#"
export default function (pi) {
  let running = false;
  const on = (name, handle) =>
    pi.on(name, (e, ctx) => {
      const id = ctx?.sessionManager?.getSessionId?.();
      if (!id) return;
      const event = handle(e);
      if (event) send(ctx.mode === "tui" ? event : "Headless", id);
    });
  on("session_start", () => "SessionStart");
  on("agent_start", () => ((running = true), "UserPromptSubmit"));
  on("agent_settled", () => ((running = false), "Stop"));
  on("ui_prompt_start", () => "Elicitation");
  on("ui_prompt_end", () => (running ? "UserPromptSubmit" : "Stop"));
  on("session_shutdown", (e) => (e?.reason === "reload" ? "" : "SessionEnd"));
}
"#;

pub fn plugin_js(agent: &str, bin: &Path, state_dir: &Path) -> String {
    let (events, send) = match agent {
        agents::AMP => (AMP_EVENTS, JS_SEND.to_string()),
        agents::PI => (PI_EVENTS, JS_SEND.replace(PI_SEND.0, PI_SEND.1)),
        _ => (OPENCODE_EVENTS, JS_SEND.to_string()),
    };
    format!(
        "const BIN = {};\nconst STATE = {};\nconst AGENT = {};\n{JS_IMPORT}\nconst MARKER = \"{MARKER}\";\n\n{send}{events}",
        js_str(bin),
        js_str(state_dir),
        Value::String(agent.into()),
    )
}

const LUA_END: &str = "-- end #overseer-hook\n";

const LUA_EVENTS: &str = r#"pcall(function()
  local seen, last, doing = false, "", {}
  local function send(event, session, behind)
    pcall(function()
      local id = maki.fn.jobstart({ BIN, "hook", "maki", event, "parent" }, {
        env = { OVERSEER_STATE_DIR = STATE },
        stdin = "pipe",
        stdout = false,
        stderr = false,
        scope = "plugin",
      })
      if not id then return end
      maki.fn.chansend(id, '{"session_id":"' .. session .. '","behind":' .. tostring(behind == true) .. "}")
      maki.fn.chanclose(id, "stdin")
    end)
  end
  local function on(name, handle)
    maki.api.create_autocmd(name, { callback = function(ev)
      local d = ev.data or {}
      if type(d.session_id) == "string" and d.session_id:match("^%w+$") then handle(d) end
    end })
  end
  on("SessionFocusChanged", function(d)
    seen = true
    if last ~= d.session_id then
      last = d.session_id
      send(doing[last] or "SessionStart", last)
    end
  end)
  on("SessionStatusChanged", function(d)
    seen = true
    local event = ({ working = "UserPromptSubmit", needs_input = "PermissionRequest", idle = "Stop" })[d.status]
    if not event then return end
    doing[d.session_id] = event ~= "Stop" and event or nil
    send(event, d.session_id, d.focused == false)
  end)
  on("TurnEnd", function(d) if not seen then send("Headless", d.session_id) end end)
  on("SessionEnd", function(d)
    doing[d.session_id] = nil
    if seen then send("SessionEnd", d.session_id, d.session_id ~= last) end
  end)
end)
"#;

const MAKI_GRANTS: &str =
    "# Written by Overseer. Remove this line to keep the file when Overseer is uninstalled.
[permissions]
run = true
fs_read = false
fs_write = false
net = false
env = false
agent = false
session_read = false
session_write = false
session_settings = false
input = false
";

fn maki_lua(bin: &Path, state_dir: &Path) -> String {
    let events = LUA_EVENTS.replacen("BIN", &js_str(bin), 1).replacen(
        "STATE }",
        &format!("{} }}", js_str(state_dir)),
        1,
    );
    format!("-- begin {MARKER}, written by Overseer\n{events}{LUA_END}")
}

/// `text` without the blocks of Overseer, and whether it had one. None when one is not whole.
fn without_block(text: &str) -> Option<(String, bool)> {
    let begin = format!("-- begin {MARKER}");
    let end = LUA_END.trim_end();
    let (mut own, mut had, mut rest) = (String::new(), false, text);
    loop {
        let (from, to) = match (rest.find(&begin), rest.find(end)) {
            (None, None) => return Some((own + rest, had)),
            (Some(from), Some(to)) if from < to => (from, to),
            _ => return None,
        };
        if rest[from + begin.len()..to].contains(&begin) {
            return None;
        }
        own.push_str(&rest[..from]);
        rest = &rest[to + end.len()..];
        rest = rest.strip_prefix('\n').unwrap_or(rest);
        had = true;
    }
}

/// The link on the way to a file of an agent, from the home folder on.
fn linked(t: &Target) -> Option<PathBuf> {
    let home = crate::home();
    let ours = |p: &&Path| p.starts_with(&t.home) || *p != home && p.starts_with(&home);
    let mut at = t.path.ancestors().take_while(ours);
    at.find(|p| p.is_symlink()).map(Path::to_path_buf)
}

fn plan_block(
    t: &Target,
    beside: &str,
    text: Option<String>,
    uninstall: bool,
    block: &str,
) -> Result<Planned, String> {
    let shown = t.path.display();
    let side = t.path.with_file_name(beside);
    if side.is_symlink() {
        return Err(format!("{} is a link; not touching it", side.display()));
    }
    let before_text = text.clone().unwrap_or_default();
    let (own, had) = without_block(&before_text)
        .ok_or_else(|| format!("{shown} holds half of Overseer's block; not touching it"))?;
    let grants = match std::fs::read_to_string(&side) {
        Ok(s) => Some(s),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(format!("{}: {e}", side.display())),
    };
    let written = grants.as_deref() == Some(MAKI_GRANTS);
    let companion = match (uninstall, &grants) {
        (true, _) if written && had => Some((side, None)),
        (true, _) => None,
        (false, None) => Some((side, Some(MAKI_GRANTS))),
        (false, Some(g)) if !crate::approval_cfg::grants(g, "permissions.run") => {
            return Err(format!(
                "{} does not grant `run`, which the hooks need; not touching it",
                side.display()
            ))
        }
        (false, Some(_)) => None,
    };
    let after_text = match uninstall {
        true if had && own.trim().is_empty() => String::new(),
        true => own,
        false => format!("{block}{own}"),
    };
    Ok(Planned {
        before: None,
        existed: text.is_some(),
        before_text,
        after: Value::Null,
        after_text,
        ours: vec![],
        owned: true,
        shared: true,
        companion,
    })
}

pub fn vibe_toml(bin: &Path, state_dir: &Path, events: &[&str]) -> String {
    let mut out = String::new();
    for ev in events {
        let main = if hooks::VIBE_MAIN_ONLY.contains(ev) {
            "match = \"main\"\n"
        } else {
            ""
        };
        out.push_str(&format!(
            "[[hooks]]\nname = \"overseer-{ev}\"\ntype = \"{ev}\"\n{main}timeout = {HOOK_TIMEOUT_SECS}.0\ncommand = {}\n\n",
            Value::String(hook_command(bin, state_dir, "vibe", ev))
        ));
    }
    out
}

pub fn copilot_json(bin: &Path, state_dir: &Path, events: &[&str]) -> String {
    let mut hooks = Map::new();
    for ev in events {
        hooks.insert(
            ev.to_string(),
            json!([{ "type": "command", "bash": hook_command(bin, state_dir, "copilot", ev), "timeoutSec": HOOK_TIMEOUT_SECS }]),
        );
    }
    pretty(&json!({ "version": 1, "hooks": hooks }))
}

fn owned_text(t: &Target, bin: &Path, state_dir: &Path) -> String {
    let kind = SPECS
        .iter()
        .find(|s| s.agent == t.agent)
        .and_then(|s| s.owned)
        .unwrap_or(Owned::Plugin);
    match kind {
        Owned::CopilotJson => copilot_json(bin, state_dir, t.events),
        Owned::VibeToml => vibe_toml(bin, state_dir, t.events),
        Owned::Plugin => plugin_js(t.agent, bin, state_dir),
        Owned::MakiLua => maki_lua(bin, state_dir),
    }
}

pub struct Planned {
    pub before: Option<Value>,
    pub before_text: String,
    pub existed: bool,
    pub after: Value,
    pub after_text: String,
    pub ours: Vec<String>,
    pub owned: bool,
    /// The file also holds what the user wrote.
    pub shared: bool,
    /// A second file to write, or to remove.
    pub companion: Option<(PathBuf, Option<&'static str>)>,
}

impl Planned {
    pub fn changed(&self) -> bool {
        if self.companion.is_some() {
            return true;
        }
        if self.owned {
            return if self.after_text.is_empty() {
                self.existed && !(self.shared && self.before_text.is_empty())
            } else {
                !self.existed || self.before_text != self.after_text
            };
        }
        match &self.before {
            Some(b) => *b != self.after,
            None => self.after != json!({}),
        }
    }
}

/// Whether Overseer's hooks are set up for an agent, so that it reports its turns itself.
pub fn hooked(agent: &str) -> bool {
    targets().iter().any(|t| t.agent == agent && installed(t))
}

pub fn installed(t: &Target) -> bool {
    std::fs::read_to_string(&t.path).is_ok_and(|s| s.contains(MARKER))
}

pub fn plan(t: &Target, uninstall: bool, bin: &Path, state_dir: &Path) -> Result<Planned, String> {
    if [agents::PI, agents::MAKI].contains(&t.agent) {
        if let Some(p) = linked(t) {
            return Err(format!("{} is a link; not touching it", p.display()));
        }
    }
    let text = match std::fs::read_to_string(&t.path) {
        Ok(s) => Some(s),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(format!("{}: {e}", t.path.display())),
    };
    let existed = text.is_some();
    if let Format::Block { beside } = t.format {
        return plan_block(t, beside, text, uninstall, &owned_text(t, bin, state_dir));
    }
    if t.format == Format::File {
        let after_text = if uninstall {
            String::new()
        } else {
            owned_text(t, bin, state_dir)
        };
        if existed && !text.as_deref().unwrap_or("").contains(MARKER) {
            return Err(format!(
                "{} exists and was not written by Overseer; not touching it",
                t.path.display()
            ));
        }
        return Ok(Planned {
            before: None,
            before_text: text.unwrap_or_default(),
            existed,
            after: Value::Null,
            after_text,
            ours: vec![],
            owned: true,
            shared: false,
            companion: None,
        });
    }
    let before: Option<Value> = match &text {
        Some(s) if !s.trim().is_empty() => Some(serde_json::from_str(s).map_err(|e| {
            format!(
                "{} is not valid JSON ({e}); not touching it",
                t.path.display()
            )
        })?),
        _ => None,
    };
    if before.as_ref().is_some_and(|b| !b.is_object()) {
        return Err(format!(
            "{} is not a JSON object; not touching it",
            t.path.display()
        ));
    }
    let mut base = before.clone().unwrap_or_else(|| json!({}));
    if !uninstall && legacy::orphaned_hooks(&base) {
        base = unmerge_marker(&base, legacy::HOOK_MARKER);
    }
    let cmd = |ev: &str| hook_command(bin, state_dir, t.agent, ev);
    let after = match (uninstall, t.format) {
        (true, _) => unmerge(&base),
        (false, Format::Flat) => merge_flat(&base, t.events, cmd),
        (false, Format::Groups(timeout)) => merge_groups(&base, t.events, cmd, timeout),
        (false, Format::GroupsWithOverrides { default, overrides }) => {
            merge_groups_with_timeout(&base, t.events, cmd, |event| {
                overrides
                    .iter()
                    .find(|(override_event, _)| *override_event == event)
                    .map_or(default, |(_, timeout)| *timeout)
            })
        }
        (false, Format::File | Format::Block { .. }) => unreachable!(),
    };
    let ours = if uninstall {
        vec![]
    } else {
        t.events.iter().map(|e| cmd(e)).collect()
    };
    Ok(Planned {
        before,
        before_text: text.unwrap_or_default(),
        existed,
        after_text: pretty(&after),
        after,
        ours,
        owned: false,
        shared: false,
        companion: None,
    })
}

fn resolved(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

fn replace_file(
    path: &Path,
    text: &str,
    check: impl FnOnce(&Path) -> Result<(), String>,
) -> Result<(), String> {
    let path = resolved(path);
    let path = path.as_path();
    if let Some(parent) = path.parent() {
        crate::mkdir_private(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    let tmp = PathBuf::from(format!(
        "{}.{}.{TMP_EXT}",
        path.display(),
        crate::board::token()?
    ));
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)
        .map_err(|e| format!("{}: {e}", tmp.display()))?;
    let done = f
        .write_all(text.as_bytes())
        .map_err(|e| format!("{}: {e}", tmp.display()))
        .and_then(|_| check(&tmp))
        .and_then(|_| {
            if let Ok(m) = std::fs::metadata(path) {
                let _ = f.set_permissions(m.permissions());
            }
            drop(f);
            std::fs::rename(&tmp, path).map_err(|e| format!("{}: {e}", path.display()))
        });
    if done.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    done
}

pub(crate) fn atomic_write(path: &Path, text: &str) -> Result<(), String> {
    replace_file(path, text, |_| Ok(()))
}

pub fn backup(src: &Path, state_dir: &Path, stamp: &str) -> Result<PathBuf, String> {
    let dir = state_dir.join("backups");
    crate::mkdir_private(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let flat: String = src
        .to_string_lossy()
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, '.' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let b = dir.join(format!("{flat}.bak-{stamp}"));
    std::fs::copy(src, &b).map_err(|e| format!("backup {}: {e}", b.display()))?;
    Ok(b)
}

pub fn write(
    t: &Target,
    p: &Planned,
    state_dir: &Path,
    stamp: &str,
) -> Result<Option<PathBuf>, String> {
    if p.owned {
        let kept = match p.shared && p.existed && !stamp.is_empty() {
            true => Some(backup(&t.path, state_dir, stamp)?),
            false => None,
        };
        match &p.companion {
            Some((side, Some(text))) => atomic_write(side, text)?,
            Some((side, None)) => {
                std::fs::remove_file(side).map_err(|e| format!("{}: {e}", side.display()))?
            }
            None => {}
        }
        if p.after_text.is_empty() {
            if p.existed {
                std::fs::remove_file(&t.path).map_err(|e| format!("{}: {e}", t.path.display()))?;
            }
        } else {
            atomic_write(&t.path, &p.after_text)?;
        }
        return Ok(kept);
    }
    let original = p.before.clone().unwrap_or_else(|| json!({}));
    validate(&original, p.after_text.as_bytes(), &p.ours)?;
    let backup = if t.path.exists() && !stamp.is_empty() {
        Some(backup(&t.path, state_dir, stamp)?)
    } else {
        None
    };
    replace_file(&t.path, &p.after_text, |tmp| {
        let reread = std::fs::read(tmp).map_err(|e| e.to_string())?;
        validate(&original, &reread, &p.ours)
    })?;
    Ok(backup)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mode {
    Install,
    Uninstall,
    Repair,
}

#[derive(Debug, Default)]
pub struct Outcome {
    pub agent: &'static str,
    pub path: PathBuf,
    pub changed: bool,
    pub written: bool,
    pub diff: String,
    pub backup: Option<PathBuf>,
    pub error: Option<String>,
    pub skipped: Option<String>,
}

impl Outcome {
    pub fn to_json(&self) -> Value {
        let mut v = json!({
            "agent": self.agent,
            "path": self.path.to_string_lossy(),
            "changed": self.changed,
            "written": self.written,
            "diff": self.diff,
        });
        if let Some(b) = &self.backup {
            v["backup"] = json!(b.to_string_lossy());
        }
        if let Some(e) = &self.error {
            v["error"] = json!(e);
        }
        if let Some(s) = &self.skipped {
            v["skipped"] = json!(s);
        }
        if let Some(n) = note(self.agent).filter(|_| {
            crate::agents::get(self.agent).is_some_and(|a| a.retrust_hooks) && self.written
        }) {
            v["note"] = json!(n);
        }
        v
    }
}

pub struct Run<'a> {
    pub mode: Mode,
    pub apply: bool,
    pub bin: &'a Path,
    pub state_dir: &'a Path,
    pub stamp: &'a str,
}

pub fn run(
    targets: &[Target],
    agents: Option<&[String]>,
    r: &Run,
    available: impl Fn(&Target) -> bool,
) -> Vec<Outcome> {
    let tmp = r.state_dir.join(crate::paths::TMP_DIR);
    let mut out = vec![];
    for t in targets {
        if agents.is_some_and(|a| !a.iter().any(|x| x == t.agent)) {
            continue;
        }
        let mut o = Outcome {
            agent: t.agent,
            path: t.path.clone(),
            ..Default::default()
        };
        let present = installed(t);
        let skip = match r.mode {
            Mode::Repair => (!present).then_some("not installed"),
            Mode::Uninstall => (!t.path.exists()).then_some("nothing to remove"),
            Mode::Install => {
                (!present && !available(t)).then_some("not configured on this station")
            }
        };
        if let Some(s) = skip {
            o.skipped = Some(s.into());
            out.push(o);
            continue;
        }
        let planned = match plan(t, r.mode == Mode::Uninstall, r.bin, r.state_dir) {
            Ok(p) => p,
            Err(e) => {
                o.error = Some(e);
                out.push(o);
                continue;
            }
        };
        o.changed = planned.changed();
        if o.changed {
            o.diff = diff(&t.path, &planned.before_text, &planned.after_text, &tmp);
        }
        if o.changed && r.apply {
            match write(t, &planned, r.state_dir, r.stamp) {
                Ok(b) => {
                    o.written = true;
                    o.backup = b;
                }
                Err(e) => o.error = Some(e),
            }
        }
        out.push(o);
    }
    out
}

pub fn status(
    targets: &[Target],
    bin: &Path,
    state_dir: &Path,
    cli: impl Fn(&str) -> bool,
) -> Value {
    let rows: Vec<Value> = crate::agents::AGENTS
        .iter()
        .filter(|a| a.coding())
        .map(|a| {
            let t = targets.iter().find(|t| t.agent == a.id);
            let present = t.is_some_and(installed);
            let current = t.is_some_and(|t| {
                present && plan(t, false, bin, state_dir).is_ok_and(|p| !p.changed())
            });
            let installed_cli = cli(a.id);
            let mut v = json!({
                "agent": a.id,
                "name": a.name,
                "mechanism": mechanism(a.id),
                "cliInstalled": installed_cli,
                "configured": t.is_some_and(|t| available(t, installed_cli)),
                "installed": present,
                "current": current,
            });
            if let Some(t) = t {
                v["path"] = json!(t.path.to_string_lossy());
            }
            if let Some(n) = note(a.id) {
                v["note"] = json!(n);
            }
            v
        })
        .collect();
    json!({ "shim": bin.to_string_lossy(), "agents": rows })
}

pub fn stamp(now_ms: i64) -> String {
    crate::util::format_rfc3339(now_ms)
        .chars()
        .filter(char::is_ascii_digit)
        .take(12)
        .collect()
}

pub fn hook_bin() -> PathBuf {
    let shim = shim_path();
    if shim.exists() {
        return shim;
    }
    std::env::current_exe()
        .and_then(|p| p.canonicalize())
        .unwrap_or(shim)
}

pub fn routes(method: &str, segs: &[&str], body: &Value, state_dir: &Path) -> Option<(u16, Value)> {
    let cli = |id: &str| crate::agents::get(id).is_some_and(crate::agents::is_installed);
    let mode = match (method, segs) {
        ("GET", ["v1", "hooks", "status"]) => {
            return Some((200, status(&targets(), &hook_bin(), state_dir, cli)));
        }
        ("POST", ["v1", "hooks", "install"]) => Mode::Install,
        ("POST", ["v1", "hooks", "uninstall"]) => Mode::Uninstall,
        _ => return None,
    };
    let agents: Option<Vec<String>> = match &body["agents"] {
        Value::Null => None,
        Value::Array(a) => Some(
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect(),
        ),
        _ => return Some(err(400, "agents must be an array of agent ids")),
    };
    let apply = body["dryRun"].as_bool() == Some(false);
    let bin = hook_bin();
    let stamp = stamp(crate::util::now_ms());
    let r = Run {
        mode,
        apply,
        bin: &bin,
        state_dir,
        stamp: &stamp,
    };
    let results: Vec<Value> = run(&targets(), agents.as_deref(), &r, |t| {
        available(t, cli(t.agent))
    })
    .iter()
    .map(Outcome::to_json)
    .collect();
    Some((200, json!({ "dryRun": !apply, "results": results })))
}

pub fn owns_globals(state_dir: &Path) -> bool {
    crate::util::same_path(state_dir, &crate::platform_state_dir())
}

pub fn points_elsewhere(t: &Target, state_dir: &Path) -> bool {
    let Ok(text) = std::fs::read_to_string(&t.path) else {
        return false;
    };
    if !text.contains(MARKER) {
        return false;
    }
    let sh = format!(
        "OVERSEER_STATE_DIR={} ",
        shell_quote(&state_dir.to_string_lossy())
    );
    !text.contains(&sh) && !text.contains(&js_str(state_dir))
}

pub fn on_daemon_start(state_dir: &Path) {
    let owner = owns_globals(state_dir);
    if owner {
        let env = crate::autostart::Env::current(state_dir);
        if let Err(e) = crate::autostart::refresh(&env, &crate::autostart::run_cmd) {
            crate::dlog::line("warn", &format!("overseer daemon: service unit: {e}"));
        }
    }
    let shim = shim_path();
    if let Ok(exe) = std::env::current_exe() {
        if let Err(e) = ensure_shim(&shim, &exe, owner) {
            eprintln!("overseer daemon: {}: {e}", shim.display());
        }
    }
    let bin = hook_bin();
    let stamp = stamp(crate::util::now_ms());
    let r = Run {
        mode: Mode::Repair,
        apply: true,
        bin: &bin,
        state_dir,
        stamp: &stamp,
    };
    let mut ts = targets();
    if !owner {
        ts.retain(|t| {
            let keep = !points_elsewhere(t, state_dir);
            if !keep {
                crate::dlog::line(
                    "warn",
                    &format!(
                        "overseer daemon: not repairing hooks in {}: they call another state dir and {} is not the default one ({}); only the daemon on the default state dir manages them",
                        t.path.display(),
                        state_dir.display(),
                        crate::platform_state_dir().display()
                    ),
                );
            }
            keep
        });
    }
    for o in run(&ts, None, &r, |_| false) {
        if o.written {
            eprintln!(
                "overseer daemon: hooks in {} now call {}",
                o.path.display(),
                r.bin.display()
            );
        }
        if o.written && crate::agents::get(o.agent).is_some_and(|a| a.retrust_hooks) {
            eprintln!("overseer daemon: {}", crate::agents::CODEX_TRUST);
        }
        if let Some(e) = o.error {
            eprintln!("overseer daemon: hook repair skipped: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    #[test]
    fn diff_does_not_write_through_files_planted_in_its_scratch_dir() {
        let d = std::env::temp_dir().join(format!("sb-diff-planted-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let scratch = d.join("scratch");
        std::fs::create_dir_all(&scratch).unwrap();
        let victim = d.join("victim");
        std::fs::write(&victim, "keep").unwrap();
        for n in ["sb-diff-a", "sb-diff-b"] {
            std::os::unix::fs::symlink(&victim, scratch.join(n)).unwrap();
        }
        let out = diff(Path::new("settings.json"), "one\n", "two\n", &scratch);
        assert!(out.contains("settings.json (merged)"), "{out}");
        assert!(out.contains("-one\n+two\n"), "{out}");
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), "keep");
        assert_eq!(std::fs::read_dir(&scratch).unwrap().count(), 2);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn specs_and_installable_agents_match_both_ways() {
        for a in crate::agents::AGENTS
            .iter()
            .filter(|a| matches!(a.hooks, Hooks::Native | Hooks::Plugin))
        {
            let n = SPECS.iter().filter(|s| s.agent == a.id).count();
            assert_eq!(
                n, 1,
                "{} declares {:?} hooks: needs exactly one spec",
                a.id, a.hooks
            );
        }
        for s in SPECS {
            let a = crate::agents::get(s.agent)
                .unwrap_or_else(|| panic!("spec for unknown agent {}", s.agent));
            let want = if s
                .owned
                .is_some_and(|o| matches!(o, Owned::Plugin | Owned::MakiLua))
            {
                Hooks::Plugin
            } else {
                Hooks::Native
            };
            assert_eq!(
                a.hooks, want,
                "{}: spec kind and descriptor disagree",
                s.agent
            );
        }
    }

    #[test]
    fn mechanism_and_note_follow_the_descriptor() {
        let m: Vec<_> = crate::agents::AGENTS
            .iter()
            .map(|a| (a.id, mechanism(a.id)))
            .collect();
        assert_eq!(
            m,
            [
                ("claude", "hooks"),
                ("codex", "hooks"),
                ("gemini", "hooks"),
                ("agy", "polling"),
                ("opencode", "plugin"),
                ("amp", "plugin"),
                ("copilot", "hooks"),
                ("cursor", "hooks"),
                ("vibe", "hooks"),
                ("pi", "plugin"),
                ("maki", "plugin"),
                ("shell", "polling"),
            ]
        );
        assert_eq!(note("codex"), Some(crate::agents::CODEX_TRUST));
        assert!(note("amp").unwrap().starts_with("Amp has no"));
        assert!(note("agy").unwrap().starts_with("No stable hook file"));
        for never in ["pi", "maki"] {
            assert!(
                note(never).unwrap().contains("without asking")
                    || note(never).unwrap().contains("never asks")
            );
        }
        for none in ["claude", "gemini", "copilot", "opencode", "shell"] {
            assert_eq!(note(none), None, "{none}");
        }
        assert_eq!(
            note("unknown"),
            Some("No hook API: finished turns come from terminal activity.")
        );
        assert!(crate::agents::get("codex").unwrap().retrust_hooks);
        assert!(!crate::agents::get("claude").unwrap().retrust_hooks);
    }

    #[test]
    fn path_with_shim_prepends_the_shim_dir_once() {
        let shim = Path::new("/h/.overseer/bin/overseer");
        assert_eq!(
            path_with_shim("/usr/bin:/bin", shim),
            "/h/.overseer/bin:/usr/bin:/bin"
        );
        assert_eq!(
            path_with_shim("/usr/bin:/h/.overseer/bin", shim),
            "/usr/bin:/h/.overseer/bin"
        );
        assert_eq!(path_with_shim("", shim), "/h/.overseer/bin");
    }

    #[cfg(unix)]
    #[test]
    fn atomic_write_uses_its_own_temporary_file_and_keeps_the_mode() {
        use std::os::unix::fs::PermissionsExt;
        let d = std::env::temp_dir().join(format!("sb-tmpname-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        let (file, other) = (d.join("a.json"), d.join("other"));
        std::fs::write(&other, "other").unwrap();
        std::fs::write(&file, "old").unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o640)).unwrap();
        let link = PathBuf::from(format!("{}.{TMP_EXT}", file.display()));
        std::os::unix::fs::symlink(&other, &link).unwrap();
        replace_file(&file, "new", |tmp| {
            assert_eq!(mode(tmp), 0o600);
            Ok(())
        })
        .unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "new");
        assert_eq!(mode(&file), 0o640);
        assert_eq!(std::fs::read_to_string(&other).unwrap(), "other");
        assert!(replace_file(&file, "bad", |_| Err("no".into())).is_err());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "new");
        atomic_write(&d.join("fresh.json"), "{}").unwrap();
        assert_eq!(mode(&d.join("fresh.json")), 0o600);
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 4);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[cfg(unix)]
    #[test]
    fn atomic_write_follows_a_symlinked_config() {
        let d = std::env::temp_dir().join(format!("sb-symlink-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("dotfiles")).unwrap();
        let real = d.join("dotfiles/settings.json");
        let link = d.join("settings.json");
        std::fs::write(&real, "{}").unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();
        atomic_write(&link, "{\"a\":1}").unwrap();
        assert!(std::fs::symlink_metadata(&link).unwrap().is_symlink());
        assert_eq!(std::fs::read_to_string(&real).unwrap(), "{\"a\":1}");
        let _ = std::fs::remove_dir_all(&d);
    }

    use super::*;

    #[test]
    fn backups_live_in_the_state_dir_with_the_full_path_in_the_name() {
        let d = std::env::temp_dir().join(format!("sb-backup-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("a")).unwrap();
        std::fs::create_dir_all(d.join("b")).unwrap();
        std::fs::write(d.join("a/settings.json"), "one").unwrap();
        std::fs::write(d.join("b/settings.json"), "two").unwrap();
        let state = d.join("state");
        let a = backup(&d.join("a/settings.json"), &state, "202601010000").unwrap();
        let b = backup(&d.join("b/settings.json"), &state, "202601010000").unwrap();
        assert_ne!(a, b);
        assert!(a.starts_with(state.join("backups")));
        assert_eq!(std::fs::read_to_string(&a).unwrap(), "one");
        assert_eq!(std::fs::read_to_string(&b).unwrap(), "two");
        assert!(!d.join("a/settings.json.bak-202601010000").exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    fn cmd(ev: &str) -> String {
        format!("/sb hook claude {ev} {MARKER}")
    }

    fn existing() -> Value {
        json!({
            "model": "opus",
            "hooks": {
                "Stop": [{"hooks": [{"type": "command", "command": "~/.claude/hooks/notify.sh"}]}],
                "PreToolUse": [{"matcher": "Bash", "hooks": [{"type": "command", "command": "rtk.sh"}]}]
            }
        })
    }

    #[test]
    fn merge_keeps_existing_and_is_idempotent() {
        let once = merge(&existing(), &["Stop", "SessionStart"], cmd);
        assert_eq!(once["model"], "opus");
        assert_eq!(once["hooks"]["Stop"].as_array().unwrap().len(), 2);
        assert_eq!(
            once["hooks"]["Stop"][0]["hooks"][0]["command"],
            "~/.claude/hooks/notify.sh"
        );
        assert_eq!(
            once["hooks"]["SessionStart"][0]["hooks"][0]["command"],
            cmd("SessionStart")
        );
        assert_eq!(
            once["hooks"]["PreToolUse"],
            existing()["hooks"]["PreToolUse"]
        );
        assert_eq!(merge(&once, &["Stop", "SessionStart"], cmd), once);
        let keys: Vec<_> = once.as_object().unwrap().keys().cloned().collect();
        assert_eq!(keys, ["model", "hooks"]);
    }

    #[test]
    fn merge_replaces_stale_command() {
        let once = merge(&existing(), &["Stop"], cmd);
        let moved = merge(&once, &["Stop"], |e| format!("/new/sb hook {e} {MARKER}"));
        let stop = moved["hooks"]["Stop"].as_array().unwrap();
        assert_eq!(stop.len(), 2);
        assert!(stop[1]["hooks"][0]["command"]
            .as_str()
            .unwrap()
            .starts_with("/new/sb"));
    }

    #[test]
    fn unmerge_restores_original() {
        let once = merge(&existing(), &["Stop", "SessionStart"], cmd);
        assert_eq!(unmerge(&once), existing());
        assert_eq!(unmerge(&existing()), existing());
    }

    #[test]
    fn validate_detects_loss() {
        let orig = existing();
        let ok = pretty(&merge(&orig, &["Stop"], cmd));
        assert!(validate(&orig, ok.as_bytes(), &[cmd("Stop")]).is_ok());
        assert!(validate(&orig, b"{", &[]).is_err());
        assert!(validate(&orig, br#"{"hooks":{}}"#, &[]).is_err());
        assert!(validate(&orig, ok.as_bytes(), &[cmd("Other")]).is_err());
    }

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("sb-install-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn target(
        d: &Path,
        agent: &'static str,
        file: &str,
        events: &'static [&'static str],
        format: Format,
    ) -> Target {
        Target {
            agent,
            path: d.join(file),
            events,
            format,
            home: d.to_path_buf(),
        }
    }

    fn go(ts: &[Target], mode: Mode, bin: &Path, state: &Path) -> Vec<Outcome> {
        let r = Run {
            mode,
            apply: true,
            bin,
            state_dir: state,
            stamp: "202610290000",
        };
        run(ts, None, &r, |_| true)
    }

    fn read(p: &Path) -> Value {
        serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap()
    }

    #[test]
    fn codex_session_end_uses_supported_timeout() {
        let d = dir("codex-timeout");
        let mut codex = targets().into_iter().find(|t| t.agent == "codex").unwrap();
        codex.path = d.join("hooks.json");
        let codex_command = |event: &str| hook_command(Path::new("/sb"), &d, "codex", event);
        let old_config = merge_groups(&json!({}), hooks::CODEX_EVENTS, codex_command, 5);
        std::fs::write(&codex.path, pretty(&old_config)).unwrap();

        let planned = plan(&codex, false, Path::new("/sb"), &d).unwrap();
        assert_eq!(
            planned.after["hooks"]["SessionEnd"][0]["hooks"][0]["timeout"],
            3
        );
        for event in hooks::CODEX_EVENTS
            .iter()
            .filter(|event| **event != "SessionEnd")
        {
            assert_eq!(planned.after["hooks"][*event][0]["hooks"][0]["timeout"], 5);
        }
    }

    fn switchboard_hooks(bin: &Path) -> Value {
        let cmd = |event: &str| {
            format!(
                "SWITCHBOARD_STATE_DIR=/s {} hook codex {event} \"$PPID\" 2>/dev/null||:;echo {{}};{}",
                bin.display(),
                legacy::HOOK_MARKER
            )
        };
        let mut v = merge_groups(&json!({}), hooks::CODEX_EVENTS, cmd, 5);
        v["hooks"]["SessionEnd"]
            .as_array_mut()
            .unwrap()
            .push(json!({ "hooks": [{ "type": "command", "command": "keep-me", "timeout": 2 }] }));
        v
    }

    fn codex_at(path: PathBuf) -> Target {
        let mut codex = targets().into_iter().find(|t| t.agent == "codex").unwrap();
        codex.path = path;
        codex
    }

    fn maki_in(d: &Path) -> Target {
        let mut t = targets().into_iter().find(|t| t.agent == "maki").unwrap();
        t.path = d.join("init.lua");
        t.home = d.to_path_buf();
        t
    }

    #[test]
    fn the_hooks_of_maki_go_next_to_what_the_user_wrote_and_leave_it_as_it_was() {
        let d = dir("maki");
        let t = [maki_in(&d)];
        let (init, grants) = (d.join("init.lua"), d.join("plugin.toml"));
        let text = |p: &Path| std::fs::read_to_string(p).unwrap_or_default();
        std::fs::write(&init, "maki.setup({})\n").unwrap();
        let o = go(&t, Mode::Install, Path::new("/s b"), &d);
        assert!(o[0].written && o[0].backup.is_some(), "{o:?}");
        assert!(text(&init).starts_with("-- begin") && text(&init).ends_with("maki.setup({})\n"));
        assert!(text(&init).contains(r#""/s b""#));
        assert!(text(&grants).contains("run = true"));
        assert!(!go(&t, Mode::Install, Path::new("/s b"), &d)[0].changed);
        assert!(go(&t, Mode::Repair, Path::new("/new"), &d)[0].written);
        assert_eq!(text(&init).matches("-- begin").count(), 1);
        assert!(go(&t, Mode::Uninstall, Path::new("/new"), &d)[0].written);
        assert_eq!(text(&init), "maki.setup({})\n");
        assert!(!grants.exists());

        std::fs::remove_file(&init).unwrap();
        std::fs::write(&grants, "[permissions]\nnet = false\n").unwrap();
        assert!(go(&t, Mode::Install, Path::new("/sb"), &d)[0].written);
        assert!(go(&t, Mode::Uninstall, Path::new("/sb"), &d)[0].written);
        assert!(!init.exists());
        assert_eq!(text(&grants), "[permissions]\nnet = false\n");
    }

    #[test]
    fn the_hooks_of_maki_are_not_forced_on_the_user() {
        let d = dir("maki-refused");
        let t = [maki_in(&d)];
        let refused = |why: &str| {
            let o = go(&t, Mode::Install, Path::new("/sb"), &d);
            assert!(!o[0].written);
            assert!(o[0].error.as_deref().unwrap().contains(why), "{o:?}");
        };
        std::fs::write(d.join("plugin.toml"), "[permissions]\nrun = false\n").unwrap();
        refused("does not grant `run`");
        std::fs::remove_file(d.join("plugin.toml")).unwrap();
        std::fs::write(d.join("plugin.toml"), "[permissions\nrun = true\n").unwrap();
        refused("does not grant `run`");
        std::fs::remove_file(d.join("plugin.toml")).unwrap();
        let whole = format!("-- begin {MARKER}\nx\n{LUA_END}");
        for half in [
            format!("-- begin {MARKER}\nx\n"),
            format!("x\n{LUA_END}"),
            format!("-- begin {MARKER}\nx\nmine()\n{whole}"),
            format!("{whole}mine()\nx\n{LUA_END}"),
        ] {
            std::fs::write(d.join("init.lua"), &half).unwrap();
            refused("half of Overseer's block");
            let o = go(&t, Mode::Uninstall, Path::new("/sb"), &d);
            assert!(o[0].error.is_some(), "{half}");
            assert_eq!(std::fs::read_to_string(d.join("init.lua")).unwrap(), half);
        }
        let twice = format!("one()\n{whole}two()\n{whole}three()\n");
        let own = "one()\ntwo()\nthree()\n".to_string();
        assert_eq!(without_block(&twice), Some((own, true)));
        #[cfg(unix)]
        {
            std::fs::remove_file(d.join("init.lua")).unwrap();
            std::fs::write(d.join("dot.lua"), "mine").unwrap();
            std::os::unix::fs::symlink(d.join("dot.lua"), d.join("init.lua")).unwrap();
            refused("is a link");
            assert_eq!(std::fs::read_to_string(d.join("dot.lua")).unwrap(), "mine");
        }
    }

    #[cfg(unix)]
    #[test]
    fn nothing_is_written_through_a_linked_folder_of_pi_or_maki() {
        let d = dir("linked");
        let dots = d.join("dots");
        std::fs::create_dir_all(&dots).unwrap();
        std::os::unix::fs::symlink(&dots, d.join("maki")).unwrap();
        let mut pi = targets().into_iter().find(|t| t.agent == "pi").unwrap();
        pi.home = d.join("agent");
        pi.path = pi.home.join("extensions/overseer.js");
        std::fs::create_dir_all(&pi.home).unwrap();
        std::os::unix::fs::symlink(&dots, pi.home.join("extensions")).unwrap();
        for t in [maki_in(&d.join("maki")), pi] {
            let o = go(&[t], Mode::Install, Path::new("/sb"), &d);
            assert!(o[0].error.as_deref().unwrap().contains("is a link"));
        }
        assert_eq!(std::fs::read_dir(&dots).unwrap().count(), 0);
    }

    #[test]
    fn the_extension_of_pi_sends_its_options() {
        let js = plugin_js("pi", Path::new("/sb"), Path::new("/s"));
        assert!(js.contains("argv: process.argv.slice(2)") && js.contains("\"Headless\""));
        let other = plugin_js("amp", Path::new("/sb"), Path::new("/s"));
        assert!(!other.contains("argv:"));
    }

    #[test]
    fn install_drops_hooks_of_a_removed_switchboard() {
        let d = dir("switchboard-orphan");
        let codex = codex_at(d.join("hooks.json"));
        let gone = d.join(".switchboard/bin/switchboard");
        std::fs::write(&codex.path, pretty(&switchboard_hooks(&gone))).unwrap();

        let out = go(
            std::slice::from_ref(&codex),
            Mode::Install,
            Path::new("/sb"),
            &d,
        );
        assert!(out[0].error.is_none(), "{:?}", out[0].error);

        let text = std::fs::read_to_string(&codex.path).unwrap();
        assert!(!text.contains(legacy::HOOK_MARKER));
        let after = read(&codex.path);
        let end = after["hooks"]["SessionEnd"].as_array().unwrap();
        assert_eq!(end.len(), 2);
        assert_eq!(end[0]["hooks"][0]["command"], "keep-me");
        assert_eq!(end[1]["hooks"][0]["timeout"], 3);
    }

    #[test]
    fn install_keeps_hooks_of_an_installed_switchboard() {
        let d = dir("switchboard-alive");
        let codex = codex_at(d.join("hooks.json"));
        let bin = d.join("switchboard");
        std::fs::write(&bin, "").unwrap();
        std::fs::write(&codex.path, pretty(&switchboard_hooks(&bin))).unwrap();

        let planned = plan(&codex, false, Path::new("/sb"), &d).unwrap();
        assert_eq!(
            planned.after["hooks"]["SessionEnd"][0]["hooks"][0]["timeout"],
            5
        );
        assert!(planned.after_text.contains(legacy::HOOK_MARKER));
    }

    #[test]
    fn repair_moves_versioned_paths_to_the_shim() {
        let d = dir("repair");
        let state = d.join("state");
        let old = Path::new("/home/u/.overseer/server/0.10.0/overseer");
        let shim = Path::new("/home/u/.overseer/bin/overseer");
        let claude = target(
            &d,
            "claude",
            "claude.json",
            hooks::CLAUDE_EVENTS,
            Format::Groups(5),
        );
        let stale = merge(&existing(), hooks::CLAUDE_EVENTS, |e| {
            hook_command(old, &state, "claude", e)
        });
        std::fs::write(&claude.path, pretty(&stale)).unwrap();
        let foreign = target(
            &d,
            "codex",
            "codex.json",
            hooks::CODEX_EVENTS,
            Format::Groups(5),
        );
        std::fs::write(&foreign.path, pretty(&existing())).unwrap();
        let ts = [claude, foreign];
        let out = go(&ts, Mode::Repair, shim, &state);
        assert!(out[0].written && out[0].backup.is_some());
        assert_eq!(out[1].skipped.as_deref(), Some("not installed"));
        let text = std::fs::read_to_string(&ts[0].path).unwrap();
        assert!(!text.contains("0.10.0") && text.contains("/home/u/.overseer/bin/overseer"));
        assert!(text.contains("~/.claude/hooks/notify.sh") && text.contains("rtk.sh"));
        assert_eq!(read(&ts[1].path), existing());
        let again = go(&ts, Mode::Repair, shim, &state);
        assert!(!again[0].changed && !again[0].written);
    }

    #[test]
    fn gemini_and_cursor_merges_keep_user_config() {
        let d = dir("merges");
        let state = d.join("state");
        let bin = Path::new("/sb");
        let gemini = target(
            &d,
            "gemini",
            "gemini.json",
            hooks::GEMINI_EVENTS,
            Format::Groups(5000),
        );
        std::fs::write(&gemini.path, r#"{"theme":"dark","hooks":{"AfterAgent":[{"matcher":"","hooks":[{"type":"command","command":"say done"}]}]}}"#).unwrap();
        let cursor = target(
            &d,
            "cursor",
            "cursor.json",
            hooks::CURSOR_EVENTS,
            Format::Flat,
        );
        std::fs::write(
            &cursor.path,
            r#"{"version":1,"hooks":{"stop":[{"command":"./mine.sh"}]}}"#,
        )
        .unwrap();
        let ts = [gemini, cursor];
        let out = go(&ts, Mode::Install, bin, &state);
        assert!(out.iter().all(|o| o.written && o.error.is_none()));
        let g = read(&ts[0].path);
        assert_eq!(g["theme"], "dark");
        assert_eq!(
            g["hooks"]["AfterAgent"][0]["hooks"][0]["command"],
            "say done"
        );
        assert_eq!(g["hooks"]["AfterAgent"][1]["hooks"][0]["timeout"], 5000);
        assert!(g["hooks"]["BeforeAgent"][0]["hooks"][0]["command"]
            .as_str()
            .unwrap()
            .contains("hook gemini BeforeAgent"));
        let c = read(&ts[1].path);
        assert_eq!(c["version"], 1);
        assert_eq!(c["hooks"]["stop"][0]["command"], "./mine.sh");
        assert!(c["hooks"]["stop"][1]["command"]
            .as_str()
            .unwrap()
            .ends_with(MARKER));
        assert!(c["hooks"]["beforeSubmitPrompt"][0]["command"]
            .as_str()
            .unwrap()
            .contains(r#"echo '{"continue":true}'"#));
        assert!(go(&ts, Mode::Install, bin, &state)
            .iter()
            .all(|o| !o.changed));
        go(&ts, Mode::Uninstall, bin, &state);
        assert_eq!(
            read(&ts[1].path)["hooks"]["stop"],
            json!([{"command": "./mine.sh"}])
        );
        assert!(read(&ts[1].path)["hooks"]
            .get("beforeSubmitPrompt")
            .is_none());
        assert_eq!(
            read(&ts[0].path)["hooks"]["AfterAgent"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn owned_files_are_generated_and_removed() {
        let d = dir("owned");
        let state = d.join("state");
        let bin = Path::new("/home/u/.overseer/bin/overseer");
        let ts = [
            target(
                &d,
                "opencode",
                "opencode/plugins/overseer.js",
                &[],
                Format::File,
            ),
            target(&d, "amp", "amp/plugins/overseer.js", &[], Format::File),
            target(
                &d,
                "copilot",
                "copilot/hooks/overseer.json",
                hooks::COPILOT_EVENTS,
                Format::File,
            ),
            target(
                &d,
                "vibe",
                "vibe/hooks.toml",
                hooks::VIBE_EVENTS,
                Format::File,
            ),
        ];
        let out = go(&ts, Mode::Install, bin, &state);
        assert!(out.iter().all(|o| o.written), "{out:?}");
        let js = std::fs::read_to_string(&ts[0].path).unwrap();
        assert!(js.contains(r#"const BIN = "/home/u/.overseer/bin/overseer";"#));
        assert!(js.contains(r#"const AGENT = "opencode";"#));
        assert!(js.contains(MARKER));
        for ev in [
            "session.status",
            "session.idle",
            "permission.asked",
            "\"Stop\"",
            "\"PermissionRequest\"",
        ] {
            assert!(js.contains(ev), "{ev}");
        }
        assert!(js.contains("export const Overseer"));
        let amp = std::fs::read_to_string(&ts[1].path).unwrap();
        assert!(amp.contains("agent.end") && amp.contains("export default function"));
        let cp = read(&ts[2].path);
        assert_eq!(cp["version"], 1);
        assert!(cp["hooks"]["agentStop"][0]["bash"]
            .as_str()
            .unwrap()
            .contains("hook copilot agentStop"));
        let vibe = std::fs::read_to_string(&ts[3].path).unwrap();
        assert_eq!(vibe.matches("[[hooks]]").count(), hooks::VIBE_EVENTS.len());
        for ev in hooks::VIBE_EVENTS {
            assert!(vibe.contains(&format!("type = \"{ev}\"\n")), "{ev}");
        }
        assert_eq!(vibe.matches("match = \"main\"").count(), 2);
        assert!(vibe.contains(r#"hook vibe post_agent \"$PPID\""#) && vibe.contains(MARKER));
        assert!(go(&ts, Mode::Repair, bin, &state)
            .iter()
            .all(|o| !o.changed));
        let moved = go(&ts, Mode::Repair, Path::new("/new/sb"), &state);
        assert!(moved.iter().all(|o| o.written));
        assert!(std::fs::read_to_string(&ts[0].path)
            .unwrap()
            .contains("/new/sb"));
        go(&ts, Mode::Uninstall, bin, &state);
        assert!(ts.iter().all(|t| !t.path.exists()));
        std::fs::write(&ts[0].path, "export default {}").unwrap();
        let out = go(&ts[..1], Mode::Install, bin, &state);
        assert!(out[0].error.is_some());
        assert_eq!(
            std::fs::read_to_string(&ts[0].path).unwrap(),
            "export default {}"
        );
    }

    #[test]
    fn install_skips_unconfigured_agents() {
        let d = dir("skip");
        let t = target(
            &d,
            "codex",
            "codex.json",
            hooks::CODEX_EVENTS,
            Format::Groups(5),
        );
        let r = Run {
            mode: Mode::Install,
            apply: false,
            bin: Path::new("/sb"),
            state_dir: &d,
            stamp: "x",
        };
        let out = run(std::slice::from_ref(&t), None, &r, |_| false);
        assert!(out[0].skipped.is_some() && !t.path.exists());
        let dry = run(std::slice::from_ref(&t), None, &r, |_| true);
        assert!(dry[0].changed && !dry[0].written && !t.path.exists());
        assert!(dry[0].diff.contains("hook codex Stop"));
    }

    #[test]
    fn hooks_calling_another_state_dir_are_foreign() {
        let d = dir("foreign");
        let t = target(
            &d,
            "claude",
            "c.json",
            hooks::CLAUDE_EVENTS,
            Format::Groups(5),
        );
        let (a, b) = (d.join("a"), d.join("b"));
        assert!(!points_elsewhere(&t, &a));
        let text = pretty(&merge(&json!({}), hooks::CLAUDE_EVENTS, |e| {
            hook_command(Path::new("/sb"), &a, "claude", e)
        }));
        std::fs::write(&t.path, text).unwrap();
        assert!(!points_elsewhere(&t, &a));
        assert!(points_elsewhere(&t, &b));
        std::fs::write(&t.path, pretty(&existing())).unwrap();
        assert!(!points_elsewhere(&t, &b));
    }

    #[test]
    fn only_the_default_state_dir_owns_globals() {
        assert!(owns_globals(&crate::platform_state_dir()));
        assert!(!owns_globals(&dir("not-default")));
    }

    #[cfg(unix)]
    #[test]
    fn shim_points_at_the_running_server() {
        let d = dir("shim");
        let shim = d.join("bin/overseer");
        let (a, b) = (d.join("0.10.0"), d.join("0.11.0"));
        std::fs::write(&a, "a").unwrap();
        std::fs::write(&b, "b").unwrap();
        assert!(ensure_shim(&shim, &a, false).unwrap());
        assert!(!ensure_shim(&shim, &b, false).unwrap());
        assert_eq!(std::fs::read_link(&shim).unwrap(), a);
        assert!(ensure_shim(&shim, &b, true).unwrap());
        assert!(!ensure_shim(&shim, &b, true).unwrap());
        assert_eq!(std::fs::read_to_string(&shim).unwrap(), "b");
        assert!(!ensure_shim(&shim, &shim, true).unwrap());
    }

    #[test]
    fn command_is_quoted_and_safe() {
        let c = hook_command(Path::new("/a b/sb"), Path::new("/st"), "claude", "Stop");
        assert_eq!(
            c,
            "OVERSEER_STATE_DIR=/st '/a b/sb' hook claude Stop \"$PPID\" 2>/dev/null||:;echo {};#overseer-hook"
        );
    }
}
