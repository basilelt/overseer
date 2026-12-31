pub mod acp;
pub mod acp_catalog;
pub mod acp_stub;
pub mod actions;
pub mod activity;
pub mod agents;
pub mod approval_cfg;
pub mod autostart;
pub mod begun;
pub mod board;
pub mod broadcast;
pub mod chat;
pub mod claude;
pub mod claude_limits;
pub mod cli;
pub mod codex;
pub mod daemon;
pub mod delegation;
pub mod deliver;
pub mod discover;
pub mod dlog;
pub mod doctor;
pub mod draft;
pub mod exec;
pub mod ext_cli;
pub mod extensions;
mod extlog;
pub mod feedback;
pub mod files;
pub mod first;
pub mod forge;
pub mod fsdirs;
mod gate;
pub mod gemini;
pub mod gh;
pub mod git;
pub mod gitgraph;
pub mod github;
pub mod gitops;
pub mod gpumon;
pub mod hold;
pub mod hooks;
pub mod http;
pub mod import;
pub mod inbox;
pub mod install;
pub mod layout;
pub mod legacy;
pub mod lifecycle;
pub mod mcp;
pub mod naming;
pub mod notes;
pub mod organize;
pub mod pasted;
pub mod paths;
pub mod peer;
pub mod plan;
pub mod ports;
pub mod power;
pub mod procs;
pub mod profiles;
pub mod proof;
pub mod proxy;
pub mod quorum;
pub mod quote;
pub mod redact;
pub mod registry;
pub mod relay;
pub mod remote;
pub mod review;
pub mod runner;
pub mod scanner;
pub mod screen;
pub mod session_tasks;
pub mod shellenv;
pub mod status;
pub mod statusline;
pub mod submodules;
pub mod sync;
pub mod sys;
pub mod sysmon;
pub mod task_agents;
pub mod task_sources;
pub mod task_transition;
pub mod tasks;
pub mod term;
pub mod termmodes;
pub mod termtheme;
pub mod tmux;
pub mod typed;
pub mod uninstall;
pub mod upgrade;
pub mod uploads;
pub mod usage;
pub mod util;
pub mod vibe;
#[cfg(any(windows, test))]
mod winacl;
pub mod workspaces;
pub mod worktrees;

use procs::{flags_after, Probe};
use registry::HookState;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use sys::DirBuilderExt;
use util::{format_rfc3339, shell_quote, ticket};

pub struct Config {
    pub station_id: String,
    pub owner: String,
    pub roots: Vec<PathBuf>,
    pub idle_after_ms: i64,
    pub mcp_hints: Vec<String>,
    pub accept_remote_commands: bool,
    pub ssh: BTreeMap<String, String>,
    pub remote_command: String,
    pub repos: BTreeMap<String, PathBuf>,
    pub worktree_dir: PathBuf,
    pub start_args: Vec<String>,
    pub memory_policy: Option<f64>,
    pub auto_concurrency: usize,
    pub auto_organize: bool,
    pub worktree_fetch: bool,
    pub worktree_stale_days: i64,
    pub session_tasks_days: i64,
    pub discover_roots: Vec<PathBuf>,
}

pub struct Ctx<'a> {
    pub claude_dir: PathBuf,
    pub codex_dir: PathBuf,
    pub gemini_dir: PathBuf,
    pub vibe_dir: PathBuf,
    pub state_dir: PathBuf,
    pub snapshot: PathBuf,
    pub now_ms: i64,
    pub probe: &'a dyn Probe,
    pub tmux: Option<tmux::Tmux>,
    pub config: Config,
}

#[derive(Default, Clone, Debug)]
pub struct Line {
    pub id: String,
    pub owner: String,
    pub station_id: String,
    pub agent: &'static str,
    pub session_id: String,
    pub key: String,
    pub ticket: Option<String>,
    pub repo: String,
    pub branch: String,
    pub worktree_path: String,
    pub state: &'static str,
    pub held_reason: Option<&'static str>,
    pub last_activity_ms: i64,
    pub cwd: String,
    pub cwd_missing: bool,
    pub volatile: bool,
    pub pid: Option<u32>,
    pub busy: bool,
    pub busy_known: bool,
    pub launch_args: Vec<String>,
    pub resume_command: String,
    pub title: Option<String>,
    pub title_override: Option<String>,
    pub tmux: Option<String>,
    pub pane: Option<String>,
    pub held_pane: Option<String>,
    pub pinned: bool,
    pub needs_input: bool,
    pub orphan: bool,
    pub duplicate: bool,
    pub rss: Option<u64>,
    pub hook: Option<HookState>,
    pub offline: bool,
    pub origin: Option<String>,
    pub env_ref: Option<String>,
    pub term_id: Option<String>,
    pub workspace_id: Option<String>,
    pub hold_pending: bool,
    pub held_at: Option<String>,
    pub notes: Vec<Value>,
}

struct Found {
    agent: &'static str,
    key: String,
    session_id: String,
    cwd: String,
    branch: Option<String>,
    activity_ms: i64,
    alive: Option<(u32, Vec<String>)>,
    busy: bool,
    busy_known: bool,
    duplicate: bool,
    archived: bool,
    title: Option<String>,
    tmux: Option<String>,
    hook: Option<HookState>,
    shared: bool,
    headless: bool,
    resumed: bool,
}

impl Found {
    fn new(agent: &'static str, session_id: String) -> Found {
        Found {
            agent,
            key: session_id.clone(),
            session_id,
            cwd: String::new(),
            branch: None,
            activity_ms: 0,
            alive: None,
            busy: false,
            busy_known: false,
            duplicate: false,
            archived: false,
            title: None,
            tmux: None,
            hook: None,
            shared: false,
            headless: false,
            resumed: false,
        }
    }
}

pub fn mkdir_private(p: &Path) -> std::io::Result<()> {
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(p)
}

#[cfg(unix)]
fn is_dedicated(state_dir: &Path, home: &Path) -> bool {
    let real = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    !real(home).starts_with(real(state_dir))
}

pub fn private_state_dir(p: &Path) -> std::io::Result<()> {
    mkdir_private(p)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(p)?.permissions().mode();
        if mode & 0o077 != 0 && mode & 0o1000 == 0 && is_dedicated(p, &home()) {
            let _ = std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode & 0o700));
        }
    }
    #[cfg(windows)]
    winacl::only_owner(p, true);
    Ok(())
}

pub fn home() -> PathBuf {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/"))
}

pub fn env_dir(var: &str, default: &str) -> PathBuf {
    std::env::var_os(var)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home().join(default))
}

pub(crate) fn expand(p: &str) -> PathBuf {
    match p.strip_prefix("~/") {
        Some(rest) => home().join(rest),
        None => PathBuf::from(p),
    }
}

fn hostname() -> String {
    static NAME: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    NAME.get_or_init(|| {
        raw_hostname()
            .or_else(|| std::fs::read_to_string("/proc/sys/kernel/hostname").ok())
            .and_then(|h| h.trim().split('.').next().map(str::to_string))
            .filter(|h| !h.is_empty())
            .unwrap_or_else(|| "station".into())
    })
    .clone()
}

#[cfg(unix)]
fn raw_hostname() -> Option<String> {
    let mut buf = [0u8; 256];
    let r = unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len()) };
    if r != 0 {
        return None;
    }
    let n = buf.iter().position(|b| *b == 0).unwrap_or(buf.len());
    Some(String::from_utf8_lossy(&buf[..n]).into_owned())
}

#[cfg(not(unix))]
fn raw_hostname() -> Option<String> {
    exec::output_within(
        &mut std::process::Command::new("hostname"),
        exec::PROBE_TIMEOUT,
    )
    .ok()
    .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
}

const EMAIL_TTL: std::time::Duration = std::time::Duration::from_secs(60);

fn git_email() -> Option<String> {
    type Slot = Option<(std::time::Instant, Option<String>)>;
    static EMAIL: std::sync::Mutex<Slot> = std::sync::Mutex::new(None);
    if let Some((at, v)) = EMAIL.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        if at.elapsed() < EMAIL_TTL {
            return v.clone();
        }
    }
    let v =
        git::git(&home().to_string_lossy(), &["config", "user.email"]).filter(|e| !e.is_empty());
    *EMAIL.lock().unwrap_or_else(|e| e.into_inner()) = Some((std::time::Instant::now(), v.clone()));
    v
}

pub fn load_config(state_dir: &Path) -> Config {
    let v: Value = std::fs::read(state_dir.join("config.json"))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or(Value::Null);
    let s = |k: &str| v[k].as_str().filter(|s| !s.is_empty()).map(str::to_string);
    let strs = |k: &str| -> Vec<String> {
        v[k].as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|r| r.as_str())
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default()
    };
    Config {
        station_id: s("stationId").unwrap_or_else(hostname),
        owner: s("owner")
            .or_else(git_email)
            .or_else(|| std::env::var("USER").ok().filter(|u| !u.is_empty()))
            .unwrap_or_else(|| "unknown".into()),
        roots: strs("roots").iter().map(|r| expand(r)).collect(),
        idle_after_ms: v["idleAfterSeconds"].as_i64().unwrap_or(600) * 1000,
        mcp_hints: strs("mcpCommands"),
        accept_remote_commands: v["acceptRemoteCommands"].as_bool().unwrap_or(false),
        ssh: v["ssh"]
            .as_object()
            .map(|m| {
                m.iter()
                    .filter_map(|(k, t)| Some((k.clone(), t.as_str()?.to_string())))
                    .collect()
            })
            .unwrap_or_default(),
        remote_command: s("remoteCommand").unwrap_or_else(|| "overseer".into()),
        repos: v["repos"]
            .as_object()
            .map(|m| {
                m.iter()
                    .filter_map(|(k, p)| Some((k.to_ascii_lowercase(), expand(p.as_str()?))))
                    .collect()
            })
            .unwrap_or_default(),
        worktree_dir: s("worktreeDir")
            .map(|p| expand(&p))
            .unwrap_or_else(paths::default_worktrees_dir),
        start_args: strs("startArgs"),
        memory_policy: (v["memoryPolicy"]["enabled"] == true).then(|| {
            v["memoryPolicy"]["thresholdPercent"]
                .as_f64()
                .unwrap_or(85.0)
        }),
        auto_concurrency: v["autoConcurrency"].as_u64().unwrap_or(2) as usize,
        auto_organize: v["autoOrganize"].as_bool().unwrap_or(false),
        worktree_fetch: v["worktreeFetch"].as_bool().unwrap_or(true),
        worktree_stale_days: v["worktreeStaleDays"].as_i64().unwrap_or(14),
        session_tasks_days: v["sessionTasksDays"].as_i64().unwrap_or(7),
        discover_roots: match v["discoverRoots"].as_array() {
            Some(a) => a.iter().filter_map(|r| r.as_str()).map(expand).collect(),
            None => [
                "~/Documents/Github",
                "~/src",
                "~/code",
                "~/projects",
                "~/dev",
            ]
            .iter()
            .map(|r| expand(r))
            .filter(|p| p.is_dir())
            .collect(),
        },
    }
}

pub fn default_state_dir() -> PathBuf {
    std::env::var_os("OVERSEER_STATE_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(platform_state_dir)
}

pub fn platform_state_dir() -> PathBuf {
    if cfg!(windows) {
        if let Some(d) = std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()) {
            return PathBuf::from(d).join(wire::STATE_DIR_NAME);
        }
    }
    let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
    if cfg!(target_os = "macos") {
        return home.join("Library/Application Support/overseer");
    }
    std::env::var_os("XDG_STATE_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".local/state"))
        .join(wire::STATE_DIR_NAME)
}

impl<'a> Ctx<'a> {
    pub fn from_env(probe: &'a dyn Probe) -> Ctx<'a> {
        let state_dir = default_state_dir();
        Ctx {
            claude_dir: agents::config_dir("claude"),
            codex_dir: agents::config_dir(agents::CODEX),
            gemini_dir: agents::config_dir(agents::GEMINI),
            vibe_dir: agents::config_dir(agents::VIBE),
            snapshot: std::env::var_os("OVERSEER_TMUX_SNAPSHOT")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(|| home().join(".local/state/tmux-snapshot/latest/state.json")),
            config: load_config(&state_dir),
            state_dir,
            now_ms: std::env::var("OVERSEER_NOW")
                .ok()
                .and_then(|s| util::parse_rfc3339(&s))
                .unwrap_or_else(util::now_ms),
            probe,
            tmux: Some(tmux::Tmux::from_env()),
        }
    }
}

pub fn line_state(
    archived: bool,
    alive: bool,
    busy: bool,
    activity_ms: i64,
    now_ms: i64,
    idle_after_ms: i64,
) -> (&'static str, Option<&'static str>) {
    if archived {
        (wire::STATE_HUNG_UP, None)
    } else if !alive {
        (wire::STATE_HELD, Some("lost"))
    } else if busy || now_ms - activity_ms <= idle_after_ms {
        (wire::STATE_ACTIVE, None)
    } else {
        (wire::STATE_IDLE, None)
    }
}

pub fn apply_marks(
    state: (&'static str, Option<&'static str>),
    held_by_user: bool,
    closed: bool,
) -> (&'static str, Option<&'static str>) {
    match state {
        (wire::STATE_HELD, _) if closed => (wire::STATE_HUNG_UP, None),
        (wire::STATE_HELD, _) if held_by_user => (wire::STATE_HELD, Some("user")),
        s => s,
    }
}

fn is_volatile(path: &str) -> bool {
    let tmp = std::env::temp_dir();
    ["/tmp/", "/private/tmp/", "/var/folders/"]
        .iter()
        .any(|p| path.starts_with(p))
        || Path::new(path).starts_with(&tmp) && tmp != Path::new("/")
}

pub fn live_cwd(recorded: &str, live: impl IntoIterator<Item = Option<String>>) -> String {
    if !recorded.is_empty() && Path::new(recorded).is_dir() {
        return recorded.to_string();
    }
    let live: Vec<String> = live
        .into_iter()
        .flatten()
        .filter(|c| !c.is_empty())
        .collect();
    live.iter()
        .find(|c| Path::new(c).is_dir())
        .or_else(|| live.first().filter(|_| recorded.is_empty()))
        .cloned()
        .unwrap_or_else(|| recorded.to_string())
}

pub fn process_cwd(recorded: &str, live: impl IntoIterator<Item = Option<String>>) -> String {
    live.into_iter()
        .flatten()
        .find(|c| !c.is_empty() && Path::new(c).is_dir())
        .unwrap_or_else(|| recorded.to_string())
}

fn claude_found(
    ctx: &Ctx,
    hooks: &HashMap<String, HookState>,
    remembered: &HashMap<String, String>,
) -> Vec<Found> {
    let mut live = claude::live(&ctx.claude_dir, ctx.probe);
    let mut owned = acp::owned_agent_sessions(&ctx.state_dir);
    owned.extend(live.iter().filter(|l| l.acp).map(|l| l.session_id.clone()));
    live.retain(|l| !owned.contains(&l.session_id));
    let mut transcripts = claude::transcripts(&ctx.claude_dir);
    transcripts.retain(|t| !owned.contains(&t.session_id));
    claude_found_from(transcripts, live, hooks, remembered)
}

fn claude_found_from(
    transcripts: Vec<claude::Transcript>,
    mut live: Vec<claude::Live>,
    hooks: &HashMap<String, HookState>,
    remembered: &HashMap<String, String>,
) -> Vec<Found> {
    let mut by_sid: BTreeMap<String, Found> = BTreeMap::new();
    type Seen = (String, Option<String>, i64, Option<String>, bool);
    let mut seen: HashMap<String, Seen> = HashMap::new();
    for t in transcripts {
        let activity = t.mtime_ms.max(t.started_ms.unwrap_or(0));
        let cwd = t.cwd.unwrap_or_default();
        seen.insert(
            t.session_id.clone(),
            (
                cwd.clone(),
                t.branch.clone(),
                activity,
                t.title.clone(),
                t.headless,
            ),
        );
        let f = by_sid
            .entry(t.session_id.clone())
            .or_insert_with(|| Found::new(agents::CLAUDE, t.session_id.clone()));
        f.cwd = cwd;
        f.branch = t.branch;
        f.activity_ms = activity;
        f.title = t.title;
        f.headless = t.headless;
    }
    let typed: HashSet<String> = live
        .iter()
        .filter(|l| l.alive.is_some() && !l.headless)
        .map(|l| l.session_id.clone())
        .collect();
    live.retain(|l| !(l.headless && l.alive.is_some() && typed.contains(&l.session_id)));
    // A headless fork names the session it copies, but it is a session of its own.
    for l in live.iter_mut().filter(|l| l.headless) {
        l.launch_id = None;
    }
    live.sort_by_key(|l| (l.launch_id.as_deref() != Some(l.session_id.as_str()), l.pid));
    let mut reported: HashMap<String, usize> = HashMap::new();
    for l in live.iter().filter(|l| l.alive.is_some()) {
        *reported.entry(l.session_id.clone()).or_default() += 1;
    }
    // A process resumed on the session a line was last in goes back to that line, unless a
    // live process still answers to the line's own key.
    let own: HashSet<&str> = live
        .iter()
        .filter(|l| l.alive.is_some())
        .flat_map(|l| [Some(l.session_id.as_str()), l.launch_id.as_deref()])
        .flatten()
        .collect();
    let mut lines_now: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for (key, now) in remembered {
        if key != now && !own.contains(key.as_str()) {
            lines_now.entry(now).or_default().insert(key);
        }
    }
    let mut taken: HashSet<String> = HashSet::new();
    let line_of = |sid: &str, taken: &HashSet<String>| {
        lines_now
            .get(sid)?
            .iter()
            .find(|k| !taken.contains(**k))
            .map(|k| k.to_string())
    };
    let mut status_ms: HashMap<String, i64> = HashMap::new();
    for l in live {
        let Some(args) = l.alive else {
            let f = by_sid
                .entry(l.session_id.clone())
                .or_insert_with(|| Found::new(agents::CLAUDE, l.session_id.clone()));
            f.cwd = live_cwd(&f.cwd, [l.cwd.clone()]);
            f.activity_ms = f.activity_ms.max(l.updated_ms);
            if !seen.contains_key(&l.session_id) {
                f.headless = l.headless;
            }
            continue;
        };
        let key = l
            .launch_id
            .as_deref()
            .and_then(|k| line_of(k, &taken))
            .unwrap_or_else(|| match l.launch_id.as_deref() {
                Some(k) if !taken.contains(k) => k.to_string(),
                _ => line_of(&l.session_id, &taken).unwrap_or_else(|| {
                    if taken.contains(&l.session_id) {
                        format!("{}~{}", l.session_id, l.pid)
                    } else {
                        l.session_id.clone()
                    }
                }),
            });
        taken.insert(key.clone());
        let f = by_sid
            .entry(key.clone())
            .or_insert_with(|| Found::new(agents::CLAUDE, key.clone()));
        if f.session_id != l.session_id {
            f.session_id = l.session_id.clone();
            if let Some((cwd, branch, activity, title, _)) = seen.get(&l.session_id) {
                f.cwd = cwd.clone();
                f.branch = branch.clone();
                f.activity_ms = *activity;
                f.title = title.clone();
            }
        }
        let was_headless = seen.get(&l.session_id).map(|s| s.4);
        f.resumed = !l.headless && was_headless == Some(true);
        f.headless = l.headless && was_headless.unwrap_or(true);
        f.shared = reported.get(&l.session_id).copied().unwrap_or(0) > 1;
        f.duplicate = f.shared;
        f.cwd = live_cwd(&f.cwd, [l.cwd.clone()]);
        f.activity_ms = f.activity_ms.max(l.updated_ms);
        f.alive = Some((l.pid, args));
        f.busy = l.busy == Some(true);
        f.busy_known = l.busy.is_some();
        f.tmux = l.tmux;
        status_ms.insert(key, l.status_ms);
    }
    let mut claimed: HashSet<String> = HashSet::new();
    for (key, now) in remembered {
        if taken.contains(key) || key == now {
            continue;
        }
        let Some((cwd, branch, activity, title, headless)) = by_sid
            .get(now)
            .filter(|f| f.alive.is_none())
            .map(|f| {
                (
                    f.cwd.clone(),
                    f.branch.clone(),
                    f.activity_ms,
                    f.title.clone(),
                    f.headless,
                )
            })
            .or_else(|| seen.get(now).cloned())
        else {
            continue;
        };
        let f = by_sid
            .entry(key.clone())
            .or_insert_with(|| Found::new(agents::CLAUDE, key.clone()));
        f.session_id = now.clone();
        f.cwd = cwd;
        f.branch = branch;
        f.activity_ms = activity;
        f.title = title;
        f.headless = headless;
        claimed.insert(now.clone());
    }
    by_sid.retain(|k, f| {
        f.alive.is_some()
            || taken.contains(k)
            || *k != f.session_id
            || !(reported.contains_key(k) || claimed.contains(k))
    });
    for f in by_sid.values_mut() {
        let Some(h) = hooks.get(&f.session_id) else {
            continue;
        };
        if f.shared && h.pid != f.alive.as_ref().map(|a| a.0) {
            continue;
        }
        f.activity_ms = f.activity_ms.max(h.at_ms);
        if f.alive.is_some() && h.at_ms > status_ms.get(&f.key).copied().unwrap_or(0) {
            f.busy = h.busy;
            f.busy_known = true;
        }
    }
    by_sid.into_values().collect()
}

// Codex TUIs share one app-server that runs the hooks, so a hook pid never names a TUI and a
// fresh `codex` shows no thread id: those are paired with threads in their cwd on times that do
// not move. A fresh process only owns a thread created after it started, or one used since.
const CODEX_SLACK_MS: i64 = 2_000;
const CODEX_TYPED_MS: i64 = 3_000;

fn codex_found(
    ctx: &Ctx,
    threads: Vec<codex::Thread>,
    hooks: &HashMap<String, HookState>,
) -> Vec<Found> {
    let mut procs: Vec<(u32, Vec<String>, Option<i64>)> = codex::fold_wrappers(
        ctx.probe
            .list()
            .into_iter()
            .filter(|(_, argv)| codex::is_session(argv))
            .collect(),
        |pid| ctx.probe.ppid(pid),
    )
    .into_iter()
    .map(|(pid, argv)| {
        let start = ctx.probe.info(pid).and_then(|i| i.start_ms);
        (pid, argv, start)
    })
    .collect();
    procs.sort_by_key(|p| (p.2, p.0));
    let ids: HashSet<&str> = threads.iter().map(|t| t.id.as_str()).collect();
    let mut owner: Vec<Option<usize>> = vec![None; threads.len()];
    let mut claimed = HashSet::new();
    for (i, t) in threads.iter().enumerate().filter(|(_, t)| !t.archived) {
        let free = |j: &usize| !claimed.contains(j);
        let hit = hooks
            .get(&t.id)
            .and_then(|h| h.pid)
            .and_then(|p| (0..procs.len()).filter(free).find(|j| procs[*j].0 == p))
            .or_else(|| {
                (0..procs.len())
                    .filter(free)
                    .find(|j| procs[*j].1.contains(&t.id) && !codex::forks(&procs[*j].1))
            });
        if let Some(j) = hit {
            claimed.insert(j);
            owner[i] = Some(j);
        }
    }
    let terms: Vec<Option<Arc<term::Term>>> = procs
        .iter()
        .map(|(pid, ..)| term::of_pid(*pid, ctx.probe))
        .collect();
    for (i, t) in threads.iter().enumerate().filter(|(_, t)| !t.archived) {
        if owner[i].is_some() {
            continue;
        }
        let hit = (0..procs.len()).find(|j| {
            !claimed.contains(j)
                && terms[*j].as_ref().and_then(|x| x.thread()).as_deref() == Some(&t.id)
        });
        if let Some(j) = hit {
            claimed.insert(j);
            owner[i] = Some(j);
        }
    }
    let bound: HashSet<String> = term::all().iter().filter_map(|x| x.thread()).collect();
    let open = |i: usize| {
        !threads[i].archived && threads[i].cwd.is_some() && !bound.contains(&threads[i].id)
    };
    let exec: Vec<bool> = procs.iter().map(|p| codex::is_exec(&p.1)).collect();
    let names_other =
        |argv: &[String], id: &str| argv.iter().any(|a| a != id && ids.contains(a.as_str()));
    let mut newest: Vec<usize> = (0..threads.len()).filter(|i| open(*i)).collect();
    newest.sort_by_key(|i| std::cmp::Reverse(threads[*i].started_ms));
    let mut recent: Vec<usize> = (0..threads.len()).filter(|i| open(*i)).collect();
    recent.sort_by_key(|i| std::cmp::Reverse(threads[*i].activity_ms));
    let typed_at = |j: usize, at: Option<i64>| {
        let s = terms[j].as_ref().map_or(0, |x| x.submit_ms());
        s > 0 && at.is_some_and(|at| (s - at).abs() <= CODEX_TYPED_MS)
    };
    let places: Vec<std::cell::OnceCell<Option<codex::Place>>> =
        vec![Default::default(); procs.len()];
    let place = |j: usize| {
        let of = || Some(codex::place(&procs[j].1, &ctx.probe.cwd(procs[j].0)?));
        places[j].get_or_init(of).as_ref()
    };
    let holds = |j: usize, t: &codex::Thread| {
        let cwd = t.cwd.as_deref();
        place(j)
            .zip(cwd)
            .is_some_and(|(p, c)| p.holds(&ctx.codex_dir, c))
    };
    // Several sessions can start in one folder at once: the prompt of the command tells whose is whose.
    let words: Vec<Option<String>> = procs
        .iter()
        .map(|p| codex::prompt_of(&p.1).map(begun::opening))
        .collect();
    for j in 0..procs.len() {
        let Some(want) = words[j].as_deref().filter(|_| !claimed.contains(&j)) else {
            continue;
        };
        let start = &procs[j].2;
        if place(j).is_none() {
            continue;
        }
        let twin = |k: usize| {
            k != j
                && !claimed.contains(&k)
                && words[k].as_deref() == Some(want)
                && place(k) == place(j)
        };
        if (0..procs.len()).any(twin) {
            continue;
        }
        let started = |i: &usize| {
            let t = &threads[*i];
            owner[*i].is_none()
                && !t.headless
                && holds(j, t)
                && start
                    .zip(t.started_ms)
                    .is_some_and(|(s, c)| c + CODEX_SLACK_MS >= s)
                && begun::of_codex(ctx, t).is_some_and(|f| begun::same(want, &f))
        };
        let mine: Vec<usize> = newest.iter().copied().filter(started).collect();
        if let [i] = mine[..] {
            if let Some(x) = &terms[j] {
                x.bind_thread(&threads[i].id);
            }
            claimed.insert(j);
            owner[i] = Some(j);
        }
    }
    // Which session such a process runs only shows in what is sent to it, not in what is left over.
    let vague: Vec<bool> = (0..procs.len())
        .map(|j| {
            let watched = terms[j].as_ref().is_some_and(|x| x.submit_ms() >= 0);
            watched && (words[j].is_some() || codex::lists(&procs[j].1))
        })
        .collect();
    let typed: Vec<Option<(i64, usize)>> = (0..procs.len())
        .map(|j| {
            let x = terms[j].as_ref().filter(|_| !claimed.contains(&j))?;
            let sent = x.sent().filter(|n| *n > 0)?;
            Some((x.submit_ms(), sent))
        })
        .collect();
    for j in (0..procs.len()).filter(|j| vague[*j]) {
        let (Some((at, count)), Some(term)) = (typed[j], &terms[j]) else {
            continue;
        };
        // The same was typed in another one, whose session may not be written down yet.
        let twin = |k: usize| {
            let close =
                |(other, n): (i64, usize)| n == count && (other - at).abs() <= 2 * CODEX_TYPED_MS;
            k != j && typed[k].is_some_and(close) && place(k) == place(j)
        };
        if place(j).is_none() || (0..procs.len()).any(twin) {
            continue;
        }
        let used = |i: &usize| {
            let t = &threads[*i];
            owner[*i].is_none()
                && !t.headless
                && holds(j, t)
                && t.activity_ms + CODEX_TYPED_MS >= at
        };
        let mut used: Vec<usize> = newest.iter().copied().filter(used).collect();
        if used.is_empty() {
            continue;
        }
        let shown = std::cell::LazyCell::new(|| begun::letters(&term.since_submit()));
        used.retain(|i| {
            begun::sent_in(ctx, &threads[*i], at, |text| {
                let text = begun::letters(text.as_bytes());
                let start: String = text.chars().take(24).collect();
                text.chars().count() == count && shown.contains(&start)
            })
        });
        if let [i] = used[..] {
            term.bind_thread(&threads[i].id);
            claimed.insert(j);
            owner[i] = Some(j);
        }
    }
    // A fork names the session it starts from, and goes on in a new one.
    let reopens = |argv: &[String]| codex::reopens(argv) && !codex::forks(argv);
    let idle: Vec<bool> = (0..procs.len())
        .map(|j| {
            let new = words[j].is_none() && !reopens(&procs[j].1);
            new && terms[j].as_ref().is_some_and(|x| x.told_nothing())
        })
        .collect();
    let mut fits_new = vec![vec![false; procs.len()]; threads.len()];
    let mut fits_used = fits_new.clone();
    for i in newest.iter().chain(recent.iter()).copied() {
        let t = &threads[i];
        for (j, (_, argv, start)) in procs.iter().enumerate() {
            let other_kind = if reopens(argv) {
                t.headless && !argv.contains(&t.id)
            } else {
                t.headless != exec[j]
            };
            let other = match codex::forks(argv) {
                true => argv.contains(&t.id),
                false => names_other(argv, &t.id),
            };
            if idle[j] || other_kind || other || !holds(j, t) {
                continue;
            }
            fits_new[i][j] = !reopens(argv)
                && start
                    .zip(t.started_ms)
                    .is_none_or(|(s, c)| c + CODEX_SLACK_MS >= s);
            fits_used[i][j] = reopens(argv)
                || !codex::forks(argv) && start.is_none_or(|s| t.activity_ms + CODEX_SLACK_MS >= s);
        }
    }
    for (order, fits, stamp) in [(newest, &fits_new, true), (recent, &fits_used, false)] {
        loop {
            let mut moved = false;
            for &i in &order {
                if owner[i].is_some() {
                    continue;
                }
                let free: Vec<usize> = (0..procs.len())
                    .filter(|j| !claimed.contains(j) && fits[i][*j])
                    .collect();
                let at = if stamp {
                    threads[i].started_ms
                } else {
                    Some(threads[i].activity_ms)
                };
                let typed: Vec<usize> = free.iter().copied().filter(|j| typed_at(*j, at)).collect();
                let pick = match (free.as_slice(), typed.as_slice()) {
                    (_, [j]) if !vague[*j] => *j,
                    ([j], _) if !vague[*j] => *j,
                    _ => continue,
                };
                if let Some(x) = &terms[pick] {
                    x.bind_thread(&threads[i].id);
                }
                claimed.insert(pick);
                owner[i] = Some(pick);
                moved = true;
            }
            if !moved {
                break;
            }
        }
    }
    threads
        .into_iter()
        .zip(owner)
        .map(|(t, j)| {
            let mut f = Found::new(agents::CODEX, t.id.clone());
            let hook = hooks.get(&t.id);
            if let Some((pid, argv, _)) = j.map(|j| &procs[j]) {
                let flags =
                    flags_after(argv, |a| agents::runs_as(agents::CODEX, a)).unwrap_or_default();
                f.alive = Some((*pid, codex::launch_flags(&flags)));
            }
            if let Some(h) = hook {
                f.busy = h.busy;
                f.busy_known = f.alive.is_some();
            } else if let Some(b) = j
                .and_then(|j| terms[j].as_ref())
                .and_then(|x| x.turn_busy(ctx.now_ms))
                .filter(|_| f.alive.is_some())
            {
                f.busy = b;
                f.busy_known = true;
            }
            f.resumed = t.headless && j.is_some_and(|j| !exec[j]);
            f.headless = t.headless && !f.resumed;
            f.cwd = t.cwd.unwrap_or_default();
            f.branch = t.branch;
            f.title = t.title;
            f.activity_ms = t
                .activity_ms
                .max(t.started_ms.unwrap_or(0))
                .max(hook.map_or(0, |h| h.at_ms));
            f.archived = t.archived;
            f
        })
        .collect()
}

fn gemini_found(ctx: &Ctx, hooks: &HashMap<String, HookState>) -> Vec<Found> {
    let mut sessions = gemini::sessions(&ctx.gemini_dir);
    if sessions.is_empty() {
        return vec![];
    }
    sessions.sort_by_key(|s| -s.activity_ms);
    let all: Vec<(u32, Vec<String>)> = ctx
        .probe
        .list()
        .into_iter()
        .filter(|(_, argv)| {
            argv.iter()
                .take(3)
                .any(|a| agents::runs_as(agents::GEMINI, a))
        })
        .collect();
    let procs: Vec<&(u32, Vec<String>)> = all
        .iter()
        .filter(|(pid, _)| {
            ctx.probe
                .ppid(*pid)
                .is_none_or(|pp| !all.iter().any(|(p, _)| *p == pp))
        })
        .collect();
    let mut claimed = HashSet::new();
    let mut cwd_taken = HashSet::new();
    let mut cwds = BTreeMap::new();
    sessions
        .into_iter()
        .map(|s| {
            let mut f = Found::new(agents::GEMINI, s.id.clone());
            let first_in_cwd = s.cwd.as_ref().is_some_and(|c| cwd_taken.insert(c.clone()));
            let hit = procs
                .iter()
                .find(|(pid, argv)| !claimed.contains(pid) && argv.contains(&s.id))
                .or_else(|| {
                    let cwd = s.cwd.as_deref().filter(|_| first_in_cwd)?;
                    procs.iter().find(|(pid, argv)| {
                        !claimed.contains(pid)
                            && !argv
                                .iter()
                                .any(|a| a == "--session-id" || a == "--resume" || a == "-r")
                            && cwds
                                .entry(*pid)
                                .or_insert_with(|| ctx.probe.cwd(*pid))
                                .as_deref()
                                == Some(cwd)
                    })
                });
            if let Some((pid, argv)) = hit {
                claimed.insert(*pid);
                let flags =
                    flags_after(argv, |a| agents::runs_as(agents::GEMINI, a)).unwrap_or_default();
                f.alive = Some((*pid, without_prompt(&procs::strip_resume(&flags))));
            }
            if let Some(h) = hooks.get(&s.id) {
                f.busy = h.busy;
                f.busy_known = f.alive.is_some();
            } else {
                busy_from_term(ctx, &mut f);
            }
            f.cwd = s.cwd.unwrap_or_default();
            f.activity_ms = s
                .activity_ms
                .max(s.started_ms.unwrap_or(0))
                .max(hooks.get(&s.id).map_or(0, |h| h.at_ms));
            f
        })
        .collect()
}

fn busy_from_term(ctx: &Ctx, f: &mut Found) {
    let busy = f
        .alive
        .as_ref()
        .and_then(|(pid, _)| term::of_pid(*pid, ctx.probe))
        .and_then(|t| t.turn_busy(ctx.now_ms));
    if let Some(b) = busy.filter(|_| !install::hooked(f.agent)) {
        f.busy = b;
        f.busy_known = true;
    }
}

fn vibe_found(
    ctx: &Ctx,
    hooks: &HashMap<String, HookState>,
    sessions: &[vibe::Session],
) -> Vec<Found> {
    let mut sessions = sessions.to_vec();
    if sessions.is_empty() {
        return vec![];
    }
    sessions.sort_by_key(|s| -s.activity_ms);
    let procs: HashMap<u32, Vec<String>> = ctx
        .probe
        .list()
        .into_iter()
        .filter(|(_, argv)| {
            argv.iter()
                .take(3)
                .any(|a| agents::runs_as(agents::VIBE, a))
        })
        .collect();
    let tui = |pid: u32| {
        let mut p = Some(pid);
        for _ in 0..4 {
            let cur = p?;
            if procs.contains_key(&cur) {
                return Some(cur);
            }
            p = ctx.probe.ppid(cur);
        }
        None
    };
    let mut claimed = HashSet::new();
    sessions
        .into_iter()
        .map(|s| {
            let mut f = Found::new(agents::VIBE, s.id.clone());
            let leased = s
                .pid
                .filter(|p| ctx.probe.info(*p).is_some())
                .and_then(tui)
                .filter(|t| !claimed.contains(t));
            let named = || {
                procs
                    .iter()
                    .find(|(pid, argv)| !claimed.contains(*pid) && argv.contains(&s.id))
                    .map(|(pid, _)| *pid)
            };
            let live = leased.or_else(named);
            if let Some(t) = live {
                claimed.insert(t);
                let flags = procs
                    .get(&t)
                    .and_then(|argv| flags_after(argv, |a| agents::runs_as(agents::VIBE, a)))
                    .unwrap_or_default();
                f.alive = Some((t, without_prompt(&procs::strip_resume(&flags))));
            }
            let hook = hooks.get(&s.id);
            if let Some(h) = hook {
                f.busy = h.busy;
                f.busy_known = f.alive.is_some();
            }
            if let (Some(h), Some((pid, _))) = (hook, &f.alive) {
                if let Some(t) = term::of_pid(*pid, ctx.probe) {
                    f.busy = term::effective_busy(
                        h.busy,
                        h.at_ms,
                        t.submit_ms(),
                        t.turn_busy(ctx.now_ms),
                    );
                    if f.busy
                        && vibe::idle(
                            vibe::turn(&s.dir),
                            (h.busy, h.at_ms),
                            t.submit_ms(),
                            ctx.now_ms,
                        )
                    {
                        f.busy = false;
                    }
                }
            }
            f.cwd = s.cwd.unwrap_or_default();
            f.title = s.title;
            f.archived = s.archived;
            f.activity_ms = s
                .activity_ms
                .max(s.started_ms.unwrap_or(0))
                .max(hook.map_or(0, |h| h.at_ms));
            f
        })
        .collect()
}

fn without_prompt(flags: &[String]) -> Vec<String> {
    let mut out = vec![];
    let mut it = flags.iter();
    while let Some(f) = it.next() {
        match f.as_str() {
            "-i" | "--prompt-interactive" | "-p" | "--prompt" => {
                it.next();
            }
            "--" => break,
            s if s.starts_with("--prompt-interactive=") || s.starts_with("--prompt=") => {}
            _ => out.push(f.clone()),
        }
    }
    out
}

fn term_found(states: &HashMap<(&'static str, String), HookState>, now_ms: i64) -> Vec<Found> {
    let mut by_sid: BTreeMap<(&'static str, String), (bool, i64, Found)> = BTreeMap::new();
    for t in term::all() {
        let i = t.info();
        let Some(a) = i
            .agent
            .as_deref()
            .and_then(agents::get)
            .filter(|a| a.polled())
        else {
            continue;
        };
        let sid = i.session.clone().unwrap_or_else(|| i.id.clone());
        let mut f = Found::new(a.id, sid.clone());
        f.cwd = i.cwd.clone();
        f.activity_ms = t.last_output_ms().max(i.created_ms);
        f.title = Some(i.title.clone());
        f.alive = (!i.exited && i.pid > 0).then(|| (i.pid, i.flags.clone()));
        let hook = states
            .get(&(a.id, hooks::term_key(&i.id)))
            .filter(|h| h.at_ms >= i.created_ms);
        let detector = t.turn_busy(now_ms).filter(|_| f.alive.is_some());
        if let Some(h) = hook {
            f.busy = term::effective_busy(h.busy, h.at_ms, t.submit_ms(), detector);
            f.busy_known = f.alive.is_some();
            f.activity_ms = f.activity_ms.max(h.at_ms);
            f.hook = Some(h.clone());
        } else if let Some(b) = detector {
            f.busy = b;
            f.busy_known = true;
        }
        let key = (a.id, sid);
        let rank = (!i.exited, i.created_ms);
        if by_sid.get(&key).is_none_or(|(l, c, _)| (*l, *c) < rank) {
            by_sid.insert(key, (rank.0, rank.1, f));
        }
    }
    by_sid.into_values().map(|(_, _, f)| f).collect()
}

pub fn snapshot_args(path: &Path) -> HashMap<String, Vec<String>> {
    let v: Value = std::fs::read(path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or(Value::Null);
    let mut out: HashMap<String, (bool, Vec<String>)> = HashMap::new();
    for p in v["panes"].as_array().into_iter().flatten() {
        let (Some(sid), Some(args)) = (p["claude_session"].as_str(), p["claude_args"].as_array())
        else {
            continue;
        };
        let guessed = p["claude_session_guessed"].as_bool().unwrap_or(false);
        let args: Vec<String> = args
            .iter()
            .filter_map(|a| a.as_str().map(str::to_string))
            .collect();
        let args = procs::strip_resume(&args);
        match out.get(sid) {
            Some((false, _)) if guessed => {}
            _ => {
                out.insert(sid.to_string(), (guessed, args));
            }
        }
    }
    out.into_iter().map(|(k, (_, a))| (k, a)).collect()
}

pub fn resume_flags(agent: &str, flags: &[String]) -> Vec<String> {
    let flags = procs::rejoin_split_json(flags);
    let Some(a) = agents::get(agent) else {
        return flags;
    };
    match a.repair {
        agents::Repair::Codex => {
            let mut flags = codex::launch_flags(&flags);
            let mode = a.mode_flags("", &flags);
            flags.splice(0..0, mode);
            flags
        }
        agents::Repair::Claude => claude::launch_flags(&flags),
        agents::Repair::None => flags,
    }
}

pub fn resume_argv(agent: &str, session_id: &str, flags: &[String]) -> Vec<String> {
    agents::get(agent)
        .and_then(|a| a.resume_argv(session_id, &resume_flags(agent, flags)))
        .unwrap_or_else(|| vec![agent.to_string()])
}

pub fn resume_command(agent: &str, cwd: &str, session_id: &str, flags: &[String]) -> String {
    let argv: Vec<String> = resume_argv(agent, session_id, flags)
        .iter()
        .map(|a| shell_quote(a))
        .collect();
    format!("cd {} && {}", shell_quote(cwd), argv.join(" "))
}

fn scan_linked(ctx: &Ctx) -> Result<Vec<Line>, String> {
    let lines = scan_now(ctx)?;
    term::link_lines(&lines);
    Ok(lines)
}

fn term_hosts_session(session_id: &str) -> bool {
    !session_id.is_empty()
        && term::all().iter().any(|t| {
            let i = t.info();
            !i.exited && i.session.as_deref() == Some(session_id)
        })
}

pub fn scan(ctx: &Ctx) -> Result<Vec<Line>, String> {
    scanner::fresh(|| scan_linked(ctx))
}

pub fn current_lines(ctx: &Ctx) -> Result<Vec<Line>, String> {
    scanner::current(|| scan_linked(ctx))
}

pub fn session_at_exit(t: &term::Info) -> Option<(String, String)> {
    let agent = t.agent.as_deref()?;
    let ctx = Ctx::from_env(&procs::System);
    let lines = scan(&ctx).ok()?;
    let pick = lines
        .iter()
        .find(|l| l.term_id.as_deref() == Some(t.id.as_str()))
        .or_else(|| {
            lines
                .iter()
                .filter(|l| {
                    l.term_id.is_none()
                        && l.pid.is_none()
                        && l.agent == agent
                        && l.cwd == t.cwd
                        && l.last_activity_ms >= t.created_ms
                })
                .max_by_key(|l| l.last_activity_ms)
        })?;
    Some((pick.session_id.clone(), pick.resume_command.clone()))
}

/// What the daemon saw one agent process show: the session it was started with (empty when not
/// known), the last one, and since when.
#[derive(Clone, Debug, PartialEq)]
struct Shown {
    first: String,
    last: String,
    since_ms: i64,
}

static SHOWN: std::sync::Mutex<Option<HashMap<u32, Shown>>> = std::sync::Mutex::new(None);

impl Shown {
    fn next(before: Option<&Shown>, first: String, session: &str, now_ms: i64) -> Shown {
        match before {
            Some(b) if b.last == session => b.clone(),
            _ => Shown {
                first,
                last: session.into(),
                since_ms: now_ms,
            },
        }
    }
}

/// How an agent process was started, from its command line.
#[derive(Debug, PartialEq)]
enum Started {
    /// On another session that was already known.
    With(String),
    /// On the session it shows.
    Here,
    /// Without naming a session.
    Fresh,
    /// On a session Overseer does not know, or the command line cannot be read.
    Unknown,
}

impl Started {
    fn session(&self) -> Option<String> {
        match self {
            Started::With(s) => Some(s.clone()),
            _ => None,
        }
    }
}

fn started_with(reg: &registry::Registry, l: &Line, argv: &[String]) -> Result<Started, String> {
    let is_id = |a: &&str| {
        a.len() >= 8
            && !a.starts_with('-')
            && a.bytes().any(|b| b.is_ascii_digit())
            && a.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    };
    let values = || {
        argv.iter()
            .map(|a| a.split_once('=').map_or(&a[..], |v| v.1))
    };
    for session in values().filter(is_id) {
        if session == l.session_id {
            return Ok(Started::Here);
        }
        if session == l.registry_key()
            || reg.home(l.agent, session)?.is_some()
            || reg.line_begun_with(l.agent, session)?.is_some()
        {
            return Ok(Started::With(session.into()));
        }
    }
    let named = |a: &String| {
        let a = a.split_once('=').map_or(&a[..], |v| v.0);
        [
            "resume",
            "--resume",
            "-r",
            "fork",
            "--session",
            "--session-id",
        ]
        .contains(&a)
    };
    Ok(match argv.is_empty() || argv.iter().any(named) {
        true => Started::Unknown,
        false => Started::Fresh,
    })
}

fn started_before(first_seen_ms: Option<i64>, ms: i64) -> bool {
    const SCAN_MS: i64 = 5000;
    first_seen_ms.is_some_and(|at| at + SCAN_MS < ms)
}

type UpsertKey = (PathBuf, u64, &'static str, String);
type Upsert = (u64, String, Vec<String>);
type Upserted = HashMap<UpsertKey, Upsert>;

fn db_id(state_dir: &Path) -> u64 {
    let Ok(m) = std::fs::metadata(state_dir.join(paths::REGISTRY_DB)) else {
        return 0;
    };
    #[cfg(unix)]
    let ino = std::os::unix::fs::MetadataExt::ino(&m);
    #[cfg(not(unix))]
    let ino = 0u64;
    let born = m
        .created()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos() as u64);
    ino ^ born.rotate_left(17)
}

static UPSERTED: std::sync::Mutex<Option<Upserted>> = std::sync::Mutex::new(None);

fn upsert_once(
    ctx: &Ctx,
    reg: &registry::Registry,
    l: &Line,
    alive: Option<&Vec<String>>,
    fallback: Option<&Vec<String>>,
    db: u64,
    done: &mut Vec<(UpsertKey, Upsert)>,
) -> Result<(String, Vec<String>), String> {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (
        &l.owner,
        &l.station_id,
        &l.repo,
        &l.branch,
        &l.worktree_path,
        &l.cwd,
        &l.ticket,
        l.state,
        l.held_reason,
        l.last_activity_ms,
        &l.session_id,
    )
        .hash(&mut h);
    (alive, fallback).hash(&mut h);
    let fp = h.finish();
    let key = (
        ctx.state_dir.clone(),
        db,
        l.agent,
        l.registry_key().to_string(),
    );
    let hit = UPSERTED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .and_then(|m| m.get(&key))
        .filter(|e| e.0 == fp)
        .map(|e| (e.1.clone(), e.2.clone()));
    if let Some(r) = hit {
        return Ok(r);
    }
    let r = reg.upsert_line(l, alive, fallback, ctx.now_ms)?;
    done.push((key, (fp, r.0.clone(), r.1.clone())));
    Ok(r)
}

type WorktreeRow = (String, Option<String>, Option<String>, bool);
type SeenTrees = HashMap<(u64, String), (WorktreeRow, i64)>;

static SEEN_TREES: std::sync::Mutex<Option<SeenTrees>> = std::sync::Mutex::new(None);
const TREE_REFRESH_MS: i64 = 3_600_000;

fn tree_unchanged(db: u64, path: &str, row: &WorktreeRow, now_ms: i64) -> bool {
    SEEN_TREES
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .and_then(|m| m.get(&(db, path.to_string())))
        .is_some_and(|(r, at)| r == row && now_ms - at < TREE_REFRESH_MS)
}

fn remember_trees(done: Vec<((u64, String), (WorktreeRow, i64))>) {
    if done.is_empty() {
        return;
    }
    let mut g = SEEN_TREES.lock().unwrap_or_else(|e| e.into_inner());
    let m = g.get_or_insert_with(HashMap::new);
    if m.len() + done.len() > 10_000 {
        m.clear();
    }
    m.extend(done);
}

fn remember_upserts(done: Vec<(UpsertKey, Upsert)>) {
    if done.is_empty() {
        return;
    }
    let mut g = UPSERTED.lock().unwrap_or_else(|e| e.into_inner());
    let m = g.get_or_insert_with(HashMap::new);
    if m.len() + done.len() > 50_000 {
        m.clear();
    }
    m.extend(done);
}

// A headless run is a program's, not a session the user opened, unless Overseer started a
// terminal for it, it was seen resumed in a terminal, or the user did something with its row. A
// run that merely descends from a terminal (a script, an agent's shell tool) is still a program's.
fn hide_headless(
    ctx: &Ctx,
    reg: &registry::Registry,
    found: Vec<Found>,
    probe_ok: bool,
) -> Result<Vec<Found>, String> {
    let kept = reg.kept_sessions()?;
    let terms: Vec<term::Info> = term::all().iter().map(|t| t.info()).collect();
    let launched = |f: &Found| {
        terms.iter().any(|i| {
            i.cmd.contains(&f.session_id)
                || !i.exited && f.alive.as_ref().is_some_and(|a| i.pid > 0 && a.0 == i.pid)
        })
    };
    let mut shown = Vec::with_capacity(found.len());
    let mut hidden = HashSet::new();
    for f in found {
        let id = (f.agent.to_string(), f.key.clone());
        if (f.headless || f.resumed) && !kept.contains(&id) {
            if !f.resumed && !launched(&f) {
                hidden.insert(id);
                continue;
            }
            reg.keep_session(f.agent, &f.key)?;
        }
        shown.push(f);
    }
    if !probe_ok {
        // Which runs are alive is unknown, so nothing is dropped for good.
        scanner::partial(agents::CLAUDE);
        scanner::partial(agents::CODEX);
        return Ok(shown);
    }
    for (task, agent, session) in reg.session_tasks()? {
        if hidden.contains(&(agent, session)) {
            tasks::discard(ctx, reg, &task);
        }
    }
    Ok(shown)
}

fn scan_now(ctx: &Ctx) -> Result<Vec<Line>, String> {
    mkdir_private(&ctx.state_dir)
        .map_err(|e| format!("cannot create {}: {e}", ctx.state_dir.display()))?;
    let reg = registry::Registry::open(&ctx.state_dir)?;
    // An empty process list is a failed probe (pid 1 always exists): it proves no loss.
    let listed = std::cell::OnceCell::new();
    let probe_ok = || *listed.get_or_init(|| !ctx.probe.list().is_empty());
    reg.conn
        .execute_batch("BEGIN IMMEDIATE")
        .map_err(|e| e.to_string())?;
    hooks::ingest(&ctx.state_dir, &reg, ctx.probe)?;
    reg.conn
        .execute_batch("COMMIT")
        .map_err(|e| e.to_string())?;
    let mut vibe_sessions = vibe::sessions(&ctx.vibe_dir);
    let pending = vibe::pending(&ctx.vibe_dir, &vibe_sessions, |p| {
        ctx.probe.info(p).is_some()
    });
    vibe_sessions.extend(pending);
    let mid_turn = |h: &HookState| h.busy || h.needs_input || h.subagents != 0 || h.tasks != 0;
    let stuck: Vec<(String, HookState)> = if vibe_sessions.is_empty() {
        vec![]
    } else {
        reg.hook_sessions(agents::VIBE)?
            .into_iter()
            .filter(|(_, h)| mid_turn(h) || h.event != "SessionEnd")
            .collect()
    };
    if !stuck.is_empty() && probe_ok() {
        let known: HashMap<&str, &vibe::Session> =
            vibe_sessions.iter().map(|s| (s.id.as_str(), s)).collect();
        for (id, mut h) in stuck {
            let Some(s) = known.get(id.as_str()) else {
                continue;
            };
            if vibe::open(&ctx.vibe_dir, &id, |p| ctx.probe.info(p).is_some()) {
                let over = h.busy
                    && vibe::turn(&s.dir).is_some_and(|t| !t.running && h.at_ms <= t.done_ms);
                if !over {
                    continue;
                }
                h.event = "Stop".to_string();
                h.busy = false;
                h.needs_input = false;
            } else {
                h.event = "SessionEnd".to_string();
                h.busy = false;
                h.needs_input = false;
                h.subagents = 0;
                h.tasks = 0;
            }
            h.at_ms = h.at_ms.max(ctx.now_ms);
            let _ = reg.put_hook_state(agents::VIBE, &id, &h);
        }
    }
    let hook_map = |agent| -> Result<HashMap<String, HookState>, String> {
        Ok(reg.hook_sessions(agent)?.into_iter().collect())
    };
    let (codex_threads, codex_parents) = codex::load(&ctx.codex_dir, &ctx.state_dir);
    let mut codex_threads = Some(codex_threads);
    let mut session_hooks: HashMap<&'static str, HashMap<String, HookState>> = HashMap::new();
    for a in agents::AGENTS.iter().filter(|a| a.sessions()) {
        let m = hook_map(a.id)?;
        session_hooks.insert(
            a.id,
            if a.id == agents::CODEX {
                codex::root_hooks(&m, &codex_parents)
            } else {
                m
            },
        );
    }
    let no_hooks = HashMap::new();
    let hooks_of = |id: &str| session_hooks.get(id).unwrap_or(&no_hooks);
    let mut term_hooks = HashMap::new();
    for a in agents::AGENTS.iter().filter(|a| a.polled()) {
        for (k, h) in reg.hook_sessions(a.id)? {
            if k.starts_with("term:") {
                term_hooks.insert((a.id, k), h);
            }
        }
    }
    let snap = snapshot_args(&ctx.snapshot);
    let panes = ctx.tmux.as_ref().map(|t| t.panes()).unwrap_or_default();
    let mut g = git::Git::default();
    let mut repo_dirs: BTreeSet<(String, String)> = BTreeSet::new();
    let mut found = vec![];
    for a in agents::AGENTS.iter().filter(|a| a.sessions()) {
        let hooks = hooks_of(a.id);
        match a.transcript {
            Some(agents::Transcript::Claude) => {
                found.extend(claude_found(ctx, hooks, &reg.divergent(a.id)?))
            }
            Some(agents::Transcript::Codex) => found.extend(codex_found(
                ctx,
                codex_threads.take().unwrap_or_default(),
                hooks,
            )),
            Some(agents::Transcript::Gemini) => found.extend(gemini_found(ctx, hooks)),
            Some(agents::Transcript::Vibe) => found.extend(vibe_found(ctx, hooks, &vibe_sessions)),
            None => {}
        }
    }
    found.extend(term_found(&term_hooks, ctx.now_ms));
    if found.iter().any(|f| f.headless || f.resumed) {
        found = hide_headless(ctx, &reg, found, probe_ok())?;
    }
    let probed: Vec<_> = found
        .into_iter()
        .map(|mut f| {
            let pid = f.alive.as_ref().map(|a| a.0);
            let term_id = pid.and_then(|p| term::owner_of(p, ctx.probe));
            if let Some(p) = pid {
                let term_cwd = term_id.as_deref().and_then(term::get).map(|t| t.info().cwd);
                f.cwd = process_cwd(&f.cwd, [ctx.probe.cwd(p), term_cwd]);
            }
            let info = (!f.cwd.is_empty()).then(|| g.info(&f.cwd)).flatten();
            if let Some(i) = &info {
                repo_dirs.insert((i.common.clone(), i.top.clone()));
            }
            let pane = pid
                .and_then(|p| tmux::pane_of(p, &panes, ctx.probe))
                .cloned();
            let rss = pid.and_then(|p| ctx.probe.rss(p));
            (f, pid, term_id, info, pane, rss)
        })
        .collect();
    for root in &ctx.config.roots {
        let mut candidates = vec![root.clone()];
        if let Ok(rd) = std::fs::read_dir(root) {
            candidates.extend(rd.flatten().map(|e| e.path()));
        }
        for c in candidates.into_iter().filter(|c| c.join(".git").exists()) {
            if let Some(i) = g.info(&c.to_string_lossy()) {
                repo_dirs.insert((i.common.clone(), i.top.clone()));
            }
        }
    }
    let mut seen = BTreeSet::new();
    let mut trees = vec![];
    for (common, top) in repo_dirs {
        if !seen.insert(common) {
            continue;
        }
        let repo = g
            .info(&top)
            .map(|i| i.repo)
            .unwrap_or_else(|| "unknown".into());
        trees.push((repo, git::worktrees(&top)));
    }
    reg.conn
        .execute_batch("BEGIN IMMEDIATE")
        .map_err(|e| e.to_string())?;
    let limited = tasks::limited_places(&reg).map_err(|(_, e)| e)?;
    let (watched, shown) = SHOWN
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .map_or((false, HashMap::new()), |m| (true, m.clone()));
    let mut showing = HashMap::new();
    let argvs: std::cell::OnceCell<HashMap<u32, Vec<String>>> = std::cell::OnceCell::new();
    let mut lines = vec![];
    let mut upserted = vec![];
    let db = db_id(&ctx.state_dir);
    for (mut f, pid, term_id, info, pane, rss) in probed {
        let branch = f
            .branch
            .filter(|b| !b.is_empty() && b != "HEAD")
            .or_else(|| info.as_ref().and_then(|i| i.branch.clone()))
            .unwrap_or_default();
        let marks = reg.marks(f.agent, &f.key)?;
        let alive = f.alive.is_some();
        let (state, held_reason) = apply_marks(
            line_state(
                f.archived,
                alive,
                f.busy,
                f.activity_ms,
                ctx.now_ms,
                ctx.config.idle_after_ms,
            ),
            marks.held_pid != 0,
            marks.closed,
        );
        let worktree_path = info
            .as_ref()
            .map(|i| i.top.clone())
            .unwrap_or_else(|| f.cwd.clone());
        let hook = if agents::get(f.agent).is_some_and(|a| a.sessions()) {
            hooks_of(f.agent)
                .get(&f.session_id)
                .filter(|h| !f.shared || h.pid == pid)
        } else {
            f.hook.as_ref()
        }
        .cloned();
        let mut l = Line {
            owner: marks.owner.clone().unwrap_or_else(|| {
                info.as_ref()
                    .and_then(|i| i.email.clone())
                    .unwrap_or_else(|| ctx.config.owner.clone())
            }),
            origin: marks.origin.clone(),
            env_ref: marks.env_ref.clone(),
            workspace_id: marks.workspace_id.clone(),
            station_id: ctx.config.station_id.clone(),
            agent: f.agent,
            ticket: marks.ticket_override.clone().or_else(|| ticket(&branch)),
            repo: info
                .as_ref()
                .map(|i| i.repo.clone())
                .unwrap_or_else(|| "unknown".into()),
            branch,
            volatile: is_volatile(&worktree_path),
            worktree_path: if worktree_path.is_empty() {
                "unknown".into()
            } else {
                worktree_path
            },
            state,
            held_reason,
            last_activity_ms: f.activity_ms,
            cwd_missing: f.cwd.is_empty() || !Path::new(&f.cwd).is_dir(),
            cwd: f.cwd,
            pid,
            busy: alive && f.busy,
            busy_known: f.busy_known,
            title: f.title,
            title_override: marks.title_override.clone(),
            notes: marks.notes.clone(),
            tmux: f.tmux,
            orphan: pane.as_ref().is_some_and(|p| !p.attached),
            pane: pane.map(|p| p.id),
            duplicate: f.duplicate,
            pinned: marks.pinned,
            needs_input: alive && hook.as_ref().is_some_and(|h| h.needs_input),
            rss,
            hook,
            term_id,
            key: f.key,
            session_id: f.session_id,
            ..Default::default()
        };
        let fallback = agents::get(f.agent)
            .is_some_and(|a| a.tmux_snapshot)
            .then(|| snap.get(&l.session_id))
            .flatten();
        if let (true, Some((_, seen))) = (f.agent == agents::CODEX, &mut f.alive) {
            let recorded = marks.launch_args.clone().unwrap_or_default();
            let ours = l.term_id.as_deref().and_then(term::get).map(|t| t.info());
            let kept = if ours.is_some() { &[][..] } else { &recorded };
            let mut known = recorded.clone();
            if let Some(i) = ours {
                known.extend(i.cmd);
                known.extend(i.flags);
            }
            let config = || approval_cfg::CodexConfig::read(Path::new(&l.cwd), &ctx.codex_dir);
            *seen = codex::carried(seen, &known, kept, config);
        }
        let term = l.term_id.as_deref().and_then(term::get);
        let place = term.as_ref().map(|t| t.info()).unwrap_or_default();
        let shows = l.session_id.clone();
        let first_of_line = shows == l.registry_key();
        let process = pid.filter(|_| alive).and_then(|p| shown.get(&p));
        let begun = match pid.filter(|_| alive && process.is_none()) {
            Some(p) => {
                let argvs = argvs.get_or_init(|| ctx.probe.list().into_iter().collect());
                started_with(&reg, &l, argvs.get(&p).map_or(&[][..], |a| a))?
            }
            None => Started::Unknown,
        };
        let home = match alive {
            true => reg.home(l.agent, &shows)?,
            false => None,
        };
        // The agent can move to another session in its terminal: a new one (/clear) goes on with
        // the task, one that was there before was only opened.
        let before = match process {
            Some(p) => Some(p.last.clone()),
            None => {
                let line = place.line_id.as_ref().filter(|_| place.agent.is_some());
                let line = line.or(marks.id.as_ref().filter(|_| alive));
                line.map_or(Ok(None), |b| reg.shown_by(b))?
                    .filter(|b| b.0 == l.agent && b.2 != shows)
                    .map(|b| b.2)
                    .or_else(|| begun.session())
            }
        }
        .filter(|b| *b != shows);
        let task = match &place.task_id {
            Some(t) => Some(t.clone()),
            None => match &before {
                Some(b) => tasks::of_session(&reg, l.agent, b).map_err(|(_, e)| e)?,
                None => None,
            }
            .filter(|t| !t.from_session())
            .map(|t| t.id),
        };
        let origin = match (&home, &task) {
            (None, Some(_)) => reg.line_begun_with(l.agent, &shows)?,
            _ => None,
        };
        let opened = task.as_ref().is_some_and(|t| {
            let own = match &home {
                Some(h) => h.task != *t,
                None => {
                    let since = match process {
                        Some(p) => (p.last != shows).then_some(p.since_ms),
                        None => (watched && place.agent.is_none()).then_some(ctx.now_ms),
                    };
                    since.is_some_and(|since| {
                        started_before(origin.as_ref().and_then(|l| l.1), since)
                    })
                }
            };
            own && !(first_of_line
                && tasks::get(&reg, t).map_or(home.is_none(), |t| {
                    t.line_id.is_some() && t.line_id == marks.id
                }))
        });
        let first = match (process, &begun) {
            (Some(p), _) => p.first.clone(),
            (None, Started::With(s)) => s.clone(),
            (None, Started::Here) => shows.clone(),
            (None, Started::Fresh) if watched => shows.clone(),
            _ => String::new(),
        };
        // The arguments of a process are those of the session it was started with.
        let own_args = marks.launch_args.as_ref().filter(|_| {
            first_of_line
                && (opened && place.agent.is_some() || first != shows)
                && (scanner::shared() || !matches!(begun, Started::Fresh))
        });
        let alive_args = f.alive.as_ref().map(|a| own_args.unwrap_or(&a.1));
        let (id, args) = upsert_once(ctx, &reg, &l, alive_args, fallback, db, &mut upserted)?;
        if alive && (marks.held_pid != 0 || marks.closed) && pid != Some(marks.held_pid as u32) {
            reg.set_mark(&id, "held_by_user", None)?;
            reg.set_mark(&id, "closed_at", None)?;
        }
        // The line left the held state (resumed) or hung up: drop stale pause marks.
        let still_held = marks.held_pid != 0 && pid == Some(marks.held_pid as u32);
        l.held_at = marks.held_at.clone();
        if l.state == wire::STATE_HELD {
            if l.held_at.is_none() && (marks.held_pid != 0 || probe_ok()) {
                let at = format_rfc3339(ctx.now_ms);
                reg.set_mark(&id, "held_at", Some(&at))?;
                l.held_at = Some(at);
            }
        } else if l.held_at.is_some() && !still_held {
            reg.set_mark(&id, "held_at", None)?;
            l.held_at = None;
        }
        l.hold_pending = marks.hold_pending;
        let restarting = !alive && term_hosts_session(&l.session_id);
        if l.hold_pending && (marks.closed || !alive && !restarting && probe_ok()) {
            reg.set_mark(&id, "hold_pending", None)?;
            l.hold_pending = false;
        }
        l.held_pane = panes
            .iter()
            .find(|p| p.held.as_deref() == Some(id.as_str()) && !p.dead)
            .map(|p| p.id.clone());
        l.id = id;
        if l.workspace_id.is_none() {
            let from_term = l.term_id.as_deref().and_then(term::workspace_of);
            if let Some(w) = from_term {
                reg.set_mark(&l.id, "workspace_id", Some(&w))?;
                l.workspace_id = Some(w);
            }
        }
        let task = task.filter(|_| !opened);
        let limited_here = [l.term_id.as_ref(), task.as_ref()]
            .into_iter()
            .flatten()
            .any(|place| limited.contains(place));
        let mut args = args;
        if let Some(p) = pid.filter(|_| alive && scanner::shared()) {
            let known = opened
                || !first.is_empty()
                || match &before {
                    Some(b) => reg.home(l.agent, b)?.is_some_and(|h| h.task.is_empty()),
                    None => false,
                };
            let whose = task
                .clone()
                .or(home.as_ref().map(|h| h.task.clone()))
                .or(known.then(String::new));
            // Kept with the session: another line can show it later.
            let started = match (&home, &f.alive) {
                // A task's terminal restarts any session with the limits of the task.
                (Some(h), _) if opened || first != shows => h.args.clone(),
                (None, _) if opened && !first_of_line => origin
                    .and_then(|o| reg.sessions_of(&o.0))
                    .map(|o| o.2)
                    .unwrap_or_default(),
                (_, Some((_, a))) if !first_of_line => a.clone(),
                _ => args.clone(),
            };
            if let Some(task) = whose {
                let now = Some(registry::Home {
                    task,
                    args: started,
                });
                if now != home {
                    reg.set_home(l.agent, &shows, now.as_ref().unwrap())?;
                }
            }
            showing.insert(p, Shown::next(process, first, &shows, ctx.now_ms));
        }
        let in_limits = limited_here
            || match first_of_line {
                true => {
                    limited.contains(&l.id) || limited.contains(&format!("{}/{shows}", l.agent))
                }
                false => tasks::of_line(&reg, &l.id)
                    .is_ok_and(|t| t.is_some_and(|t| limited.contains(&t.id))),
            };
        if args.is_empty() || !first_of_line {
            if let Some(h) = reg.home(l.agent, &shows)? {
                args = h.args;
            }
        }
        l.resume_command = match in_limits {
            true => format!("overseer resume {}", l.id),
            false => resume_command(l.agent, &l.cwd, &l.session_id, &args),
        };
        l.launch_args = args;
        lines.push(l);
    }
    let mut wrote = vec![];
    for (repo, list) in trees {
        for w in list {
            let t = w.branch.as_deref().and_then(ticket);
            let row: WorktreeRow = (
                repo.clone(),
                w.branch.clone(),
                t.clone(),
                w.prunable || is_volatile(&w.path),
            );
            if tree_unchanged(db, &w.path, &row, ctx.now_ms) {
                continue;
            }
            reg.upsert_worktree(
                &w.path,
                &repo,
                w.branch.as_deref(),
                t.as_deref(),
                row.3,
                ctx.now_ms,
            )?;
            wrote.push(((db, w.path.clone()), (row, ctx.now_ms)));
        }
    }
    reg.conn
        .execute_batch("COMMIT")
        .map_err(|e| e.to_string())?;
    remember_upserts(upserted);
    remember_trees(wrote);
    if scanner::shared() {
        for (pid, was) in shown {
            if ctx.probe.ppid(pid).is_some() {
                showing.entry(pid).or_insert(was);
            }
        }
        *SHOWN.lock().unwrap_or_else(|e| e.into_inner()) = Some(showing);
    }
    lines.sort_by_key(|l| -l.last_activity_ms);
    Ok(lines)
}

pub mod wire {
    include!("../contract/wire.rs");
}

pub const RECENT_MS: i64 = 7 * 24 * 3600 * 1000;

#[derive(Default)]
pub struct LineFilter {
    all: bool,
    ticket: Option<String>,
    repo: Option<String>,
    state: Option<String>,
}

impl LineFilter {
    pub fn new(
        all: bool,
        ticket: Option<&str>,
        repo: Option<&str>,
        state: Option<&str>,
    ) -> LineFilter {
        LineFilter {
            all,
            ticket: ticket.map(|t| util::ticket(t).unwrap_or_else(|| t.to_ascii_uppercase())),
            repo: repo.map(str::to_ascii_lowercase),
            state: state.map(str::to_string),
        }
    }

    pub fn matches(&self, l: &Line, now_ms: i64) -> bool {
        (self.all || l.recent(now_ms))
            && self
                .ticket
                .as_ref()
                .is_none_or(|t| l.ticket.as_ref() == Some(t))
            && self
                .repo
                .as_ref()
                .is_none_or(|r| l.repo.to_ascii_lowercase().contains(r.as_str()))
            && self.state.as_ref().is_none_or(|s| l.state == *s)
    }
}

impl Line {
    pub fn registry_key(&self) -> &str {
        if self.key.is_empty() {
            &self.session_id
        } else {
            &self.key
        }
    }

    pub fn alive(&self) -> bool {
        self.pid.is_some()
    }

    pub fn recent(&self, now_ms: i64) -> bool {
        self.alive()
            || self.pinned
            || self.held_reason == Some("user")
            || now_ms - self.last_activity_ms <= RECENT_MS
    }

    pub fn to_json(&self) -> Value {
        let mut line = json!({
            "id": self.id,
            "owner": self.owner,
            "stationId": self.station_id,
            "agent": self.agent,
            "agentSessionId": self.session_id,
            "repo": self.repo,
            "branch": self.branch,
            "worktreePath": self.worktree_path,
            "origin": self.origin.as_deref().unwrap_or("dev"),
            "state": self.state,
            "lastActivityAt": format_rfc3339(self.last_activity_ms),
        });
        if let Some(t) = &self.ticket {
            line["ticketKey"] = json!(t);
        }
        if let Some(e) = &self.env_ref {
            line["envRef"] = json!(e);
        }
        let mut local = json!({
            "busy": self.busy,
            "needsInput": self.needs_input,
            "pinned": self.pinned,
            "orphan": self.orphan,
            "duplicate": self.duplicate,
            "cwd": self.cwd,
            "cwdMissing": self.cwd_missing,
            "volatile": self.volatile,
            "launchArgs": self.launch_args,
            "resumeCommand": self.resume_command,
            "resumeVerified": agents::get(self.agent).is_some_and(|a| a.resume_verified),
            "titleOverride": self.title_override,
            "notes": self.notes,
        });
        if let Some(p) = self.pid {
            local["pid"] = json!(p);
        }
        if let Some(r) = self.rss {
            local["rssBytes"] = json!(r);
        }
        if let Some(r) = self.held_reason {
            local["heldReason"] = json!(r);
        }
        if let Some(a) = &self.held_at {
            local["heldAt"] = json!(a);
        }
        if self.hold_pending {
            local["holdPending"] = json!(true);
        }
        let live =
            |n: fn(&HookState) -> i64| self.hook.as_ref().filter(|_| self.alive()).map_or(0, n);
        local["subagents"] = json!(live(|h| h.subagents));
        local["tasks"] = json!(live(|h| h.tasks));
        if let Some(t) = &self.title {
            local["title"] = json!(t);
        }
        if let Some(t) = &self.term_id {
            local["termId"] = json!(t);
        }
        if let Some(w) = &self.workspace_id {
            local["workspaceId"] = json!(w);
        }
        if let Some(p) = self.pane.as_ref().or(self.held_pane.as_ref()) {
            local["tmuxPane"] = json!(p);
        }
        if let Some(t) = &self.tmux {
            if let Some((session, pane)) = t.split_once(':') {
                local["tmuxSession"] = json!(session);
                if local.get("tmuxPane").is_none() {
                    if let Some((_, p)) = pane.rsplit_once('.') {
                        local["tmuxPane"] = json!(p);
                    }
                }
            }
        }
        json!({ "line": line, "local": local })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_process_remembers_the_session_it_started_with_and_since_when_it_shows_the_last() {
        let a = Shown::next(None, "a".into(), "a", 10);
        assert_eq!(Shown::next(Some(&a), "a".into(), "a", 20), a);
        let b = Shown::next(Some(&a), a.first.clone(), "b", 30);
        assert_eq!((&b.first[..], &b.last[..], b.since_ms), ("a", "b", 30));
        assert!(started_before(Some(1_000), 10_000));
        assert!(!started_before(Some(9_000), 10_000), "one scan late");
        assert!(!started_before(None, 10_000));
    }

    #[test]
    fn the_command_line_tells_the_session_a_process_was_started_on() {
        let dir = std::env::temp_dir().join(format!("sb-started-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let reg = registry::Registry::open(&dir).unwrap();
        let line = |s: &str| Line {
            agent: agents::CODEX,
            session_id: s.into(),
            state: "idle",
            ..Default::default()
        };
        let (known, now) = (
            "0199aaaa-1111-7000-8000-000000000001",
            "0199aaaa-1111-7000-8000-000000000002",
        );
        reg.upsert_line(&line(known), None, None, 1000).unwrap();
        let started = |argv: &[&str]| {
            let argv: Vec<String> = argv.iter().map(|a| a.to_string()).collect();
            started_with(&reg, &line(now), &argv).unwrap()
        };
        assert_eq!(
            started(&["codex", "resume", "-c", "x=\"y\"", known]),
            Started::With(known.into())
        );
        assert_eq!(started(&["codex", "resume", now]), Started::Here);
        assert_eq!(
            started(&["claude", &format!("--session-id={now}")]),
            Started::Here
        );
        let other = "0199aaaa-1111-7000-8000-000000000003";
        assert_eq!(started(&["codex", "resume", other]), Started::Unknown);
        assert_eq!(started(&["codex", "resume", "--last"]), Started::Unknown);
        assert_eq!(started(&[]), Started::Unknown);
        assert_eq!(started(&["codex", "-m", "gpt-5.4"]), Started::Fresh);
        drop(reg);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn the_state_dir_is_closed_only_when_it_is_overseers_own() {
        use std::os::unix::fs::PermissionsExt;
        let base = std::env::temp_dir().join(format!("ov-private-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let after = |name: &str, files: &[&str], mode: u32| {
            let d = base.join(name);
            std::fs::create_dir_all(&d).unwrap();
            for f in files {
                std::fs::write(d.join(f), "").unwrap();
            }
            std::fs::set_permissions(&d, std::fs::Permissions::from_mode(mode)).unwrap();
            private_state_dir(&d).unwrap();
            std::fs::metadata(&d).unwrap().permissions().mode() & 0o7777
        };
        assert_eq!(after("empty", &[], 0o755), 0o700);
        assert_eq!(
            after("enrolled", &["config.json", "sync.log"], 0o755),
            0o700
        );
        assert_eq!(after("used", &["overseer.db"], 0o775), 0o700);
        assert_eq!(after("sticky", &[], 0o1777), 0o1777);
        private_state_dir(&base.join("new/state")).unwrap();
        let made = std::fs::metadata(base.join("new/state")).unwrap();
        assert_eq!(made.permissions().mode() & 0o777, 0o700);
        let (user, link) = (base.join("user"), base.join("user-link"));
        std::fs::create_dir_all(user.join("state")).unwrap();
        std::os::unix::fs::symlink(&user, &link).unwrap();
        for above in [&user, &link, &base] {
            assert!(!is_dedicated(above, &user) && !is_dedicated(above, &link));
        }
        assert!(is_dedicated(&user.join("state"), &link));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn a_leading_tilde_slash_expands_to_the_home_directory() {
        assert_eq!(expand("~/a/b"), home().join("a/b"));
        for p in ["/a", "~", "~x/a", "rel"] {
            assert_eq!(expand(p), PathBuf::from(p));
        }
    }

    #[test]
    fn codex_resume_config_override_selects_embedded_mode() {
        let flags = vec![
            "-c".to_string(),
            "mcp_servers.overseer.args=[\"mcp\"]".to_string(),
        ];
        assert_eq!(
            resume_flags("codex", &flags),
            ["--no-daemon", "-c", "mcp_servers.overseer.args=[\"mcp\"]",]
        );
    }

    #[test]
    fn unchanged_worktrees_are_not_rewritten_every_scan() {
        let row: WorktreeRow = ("github.com/a/b".into(), Some("main".into()), None, false);
        let db = 0xfeed_u64 ^ std::process::id() as u64;
        assert!(!tree_unchanged(db, "/w/x", &row, 1_000));
        remember_trees(vec![((db, "/w/x".into()), (row.clone(), 1_000))]);
        assert!(tree_unchanged(db, "/w/x", &row, 2_000));
        assert!(!tree_unchanged(db + 1, "/w/x", &row, 2_000));
        let mut moved = row.clone();
        moved.1 = Some("feat/y".into());
        assert!(!tree_unchanged(db, "/w/x", &moved, 2_000));
        assert!(!tree_unchanged(db, "/w/x", &row, 1_000 + TREE_REFRESH_MS));
    }
}
