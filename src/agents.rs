use serde_json::{json, Value};
use std::process::Command;
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub const EFFORTS: &[&str] = &["low", "medium", "high", "max"];
pub const AGY_EFFORTS: &[&str] = &["low", "medium", "high", "xhigh", "max"];

type Argv = &'static [&'static str];
type Renames = &'static [(&'static str, &'static str)];

pub enum Install {
    None,
    Command(&'static str),
    Manual(&'static str),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Transcript {
    Claude,
    Codex,
    Gemini,
    Vibe,
    Pi,
    Maki,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Process {
    ArgContains(&'static str),
    BinOrScript {
        bin: &'static str,
        script: &'static str,
    },
    BinOrPackage {
        bin: &'static str,
        package: &'static str,
    },
    BinOrNative {
        bins: &'static [&'static str],
    },
}

impl Process {
    pub fn matches(self, arg: &str) -> bool {
        match self {
            Process::ArgContains(s) => arg.contains(s),
            Process::BinOrScript { bin, script } => {
                let base = arg.rsplit('/').next().unwrap_or(arg);
                base == bin || base == script
            }
            Process::BinOrPackage { bin, package } => {
                let base = arg.rsplit('/').next().unwrap_or(arg);
                base == bin || arg.contains(package)
            }
            Process::BinOrNative { bins } => {
                let base = arg.rsplit(['/', '\\']).next().unwrap_or(arg);
                bins.contains(&base)
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mcp {
    None,
    Claude,
    Codex,
    Vibe,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hooks {
    Native,
    Plugin,
    Polling,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ProfileKind {
    Claude,
    Codex,
    MarkdownSubagents,
    Opencode,
    Vibe,
    Plain,
    Shell,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Repair {
    None,
    Claude,
    Codex,
}

pub const CODEX_TRUST: &str = "Codex runs new or edited hooks only after you trust them: start codex and choose Review hooks or Trust all at the \"Hooks need review\" prompt, or run /hooks inside it. codex exec cannot review hooks. Overseer never edits config.toml.";

pub struct StartupPrompt {
    pub marker: &'static str,
    pub cursor: char,
    pub accept_label: &'static str,
    pub accept: &'static [u8],
    pub select_then_accept: &'static [u8],
}

pub struct ConfigDir {
    pub env: Option<&'static str>,
    pub default: &'static str,
}

pub struct Agent {
    pub id: &'static str,
    pub name: &'static str,
    pub bin: &'static str,
    pub install: Install,
    pub config: Option<ConfigDir>,
    pub auto_approve: Option<&'static [&'static str]>,
    pub approval_overrides: &'static [&'static str],
    pub effort_levels: &'static [&'static str],
    pub transcript: Option<Transcript>,
    pub process: Option<Process>,
    pub subagent_models: Option<&'static [&'static str]>,
    pub subagent_effort: bool,
    pub oauth_limits: bool,
    pub embedded_daemon: bool,
    pub metered: bool,
    pub mcp: Mcp,
    pub hooks: Hooks,
    pub hook_note: Option<&'static str>,
    pub retrust_hooks: bool,
    pub hooks_need_cli: bool,
    pub profile: ProfileKind,
    pub repair: Repair,
    pub start_args: bool,
    pub tmux_snapshot: bool,
    pub positional_prompt: bool,
    pub verified: bool,
    pub turns: bool,
    pub resume_verified: bool,
    pub models: Option<&'static [&'static str]>,
    pub model_flag: Option<&'static str>,
    pub effort: Option<(Argv, Renames)>,
    pub session: Option<&'static [&'static str]>,
    pub prompt: Option<&'static str>,
    pub resume: Option<&'static [&'static str]>,
    pub cont: Option<&'static [&'static str]>,
    pub startup_prompt: Option<StartupPrompt>,
    pub reads_box: bool,
}

const NONE: Agent = Agent {
    id: "",
    name: "",
    bin: "",
    install: Install::None,
    config: None,
    auto_approve: None,
    approval_overrides: &[],
    effort_levels: EFFORTS,
    transcript: None,
    process: None,
    subagent_models: None,
    subagent_effort: false,
    oauth_limits: false,
    embedded_daemon: false,
    metered: false,
    mcp: Mcp::None,
    hooks: Hooks::Polling,
    hook_note: None,
    retrust_hooks: false,
    hooks_need_cli: false,
    profile: ProfileKind::Plain,
    repair: Repair::None,
    start_args: false,
    tmux_snapshot: false,
    positional_prompt: false,
    verified: true,
    turns: false,
    resume_verified: false,
    models: None,
    model_flag: None,
    effort: None,
    session: None,
    prompt: None,
    resume: None,
    cont: None,
    startup_prompt: None,
    reads_box: false,
};

pub static AGENTS: &[Agent] = &[
    Agent {
        id: CLAUDE,
        reads_box: true,
        startup_prompt: Some(StartupPrompt {
            marker: "Itrustthisfolder",
            cursor: '❯',
            accept_label: "Yes",
            accept: b"\r",
            select_then_accept: b"\x1b[B\r",
        }),
        transcript: Some(Transcript::Claude),
        process: Some(Process::ArgContains("claude")),
        subagent_effort: true,
        oauth_limits: true,
        metered: true,
        mcp: Mcp::Claude,
        hooks: Hooks::Native,
        profile: ProfileKind::Claude,
        repair: Repair::Claude,
        start_args: true,
        tmux_snapshot: true,
        positional_prompt: true,
        auto_approve: Some(&["--permission-mode", "auto"]),
        approval_overrides: &[
            "--permission-mode",
            "--dangerously-skip-permissions",
            "--allow-dangerously-skip-permissions",
        ],
        config: Some(ConfigDir {
            env: Some("CLAUDE_CONFIG_DIR"),
            default: ".claude",
        }),
        name: "Claude Code",
        bin: "claude",
        install: Install::Command("curl -fsSL https://claude.ai/install.sh | bash"),
        turns: true,
        resume_verified: true,
        models: Some(&["opus", "sonnet", "haiku", "fable"]),
        model_flag: Some("--model"),
        effort: Some((&["--effort", "{}"], &[])),
        session: Some(&["--session-id", "{}"]),
        resume: Some(&["{flags}", "--resume", "{id}"]),
        cont: Some(&["{flags}", "--continue"]),
        ..NONE
    },
    Agent {
        id: CODEX,
        transcript: Some(Transcript::Codex),
        process: Some(Process::BinOrScript {
            bin: "codex",
            script: "codex.js",
        }),
        metered: true,
        mcp: Mcp::Codex,
        hooks: Hooks::Native,
        hook_note: Some(CODEX_TRUST),
        retrust_hooks: true,
        profile: ProfileKind::Codex,
        repair: Repair::Codex,
        positional_prompt: true,
        reads_box: true,
        auto_approve: Some(&["--ask-for-approval", "never"]),
        approval_overrides: &[
            "--ask-for-approval",
            "-a",
            "--full-auto",
            "--yolo",
            "--dangerously-bypass-approvals-and-sandbox",
            "--approve-for-me",
        ],
        config: Some(ConfigDir {
            env: Some("CODEX_HOME"),
            default: ".codex",
        }),
        name: "Codex",
        bin: "codex",
        install: Install::Command("npm install -g @openai/codex"),
        turns: true,
        resume_verified: true,
        model_flag: Some("-m"),
        effort: Some((&["-c", "model_reasoning_effort={}"], &[("max", "xhigh")])),
        resume: Some(&["resume", "{flags}", "{id}"]),
        cont: Some(&["resume", "{flags}", "--last"]),
        embedded_daemon: true,
        ..NONE
    },
    Agent {
        id: GEMINI,
        transcript: Some(Transcript::Gemini),
        process: Some(Process::BinOrPackage {
            bin: "gemini",
            package: "/@google/gemini-cli/",
        }),
        metered: true,
        hooks: Hooks::Native,
        hooks_need_cli: true,
        profile: ProfileKind::MarkdownSubagents,
        auto_approve: Some(&["--approval-mode=yolo"]),
        approval_overrides: &["--approval-mode", "--approvalMode", "--yolo", "-y"],
        config: Some(ConfigDir {
            env: None,
            default: ".gemini",
        }),
        name: "Gemini CLI",
        bin: "gemini",
        install: Install::Command("npm install -g @google/gemini-cli"),
        model_flag: Some("-m"),
        session: Some(&["--session-id", "{}"]),
        prompt: Some("-i"),
        resume: Some(&["{flags}", "--resume", "{id}"]),
        cont: Some(&["{flags}", "--resume", "latest"]),
        ..NONE
    },
    Agent {
        id: "agy",
        metered: true,
        subagent_models: Some(&["inherit", "flash", "pro"]),
        hook_note: Some("No stable hook file for the Antigravity CLI yet: finished turns come from terminal activity."),
        profile: ProfileKind::MarkdownSubagents,
        effort_levels: AGY_EFFORTS,
        auto_approve: Some(&["--mode=auto"]),
        approval_overrides: &["--mode", "--dangerously-skip-permissions"],
        name: "Antigravity",
        bin: "agy",
        install: Install::Manual("see https://antigravity.google/download"),
        model_flag: Some("--model"),
        effort: Some((&["--effort", "{}"], &[])),
        prompt: Some("-i"),
        resume: Some(&["{flags}", "--conversation", "{id}"]),
        cont: Some(&["{flags}", "--continue"]),
        ..NONE
    },
    Agent {
        id: OPENCODE,
        metered: true,
        hooks: Hooks::Plugin,
        profile: ProfileKind::Opencode,
        auto_approve: Some(&["--auto"]),
        approval_overrides: &["--auto"],
        name: "opencode",
        bin: "opencode",
        install: Install::Command("npm install -g --allow-scripts=opencode-ai opencode-ai"),
        model_flag: Some("-m"),
        prompt: Some("--prompt"),
        resume: Some(&["{flags}", "--session", "{id}"]),
        cont: Some(&["{flags}", "--continue"]),
        ..NONE
    },
    Agent {
        id: AMP,
        hooks: Hooks::Plugin,
        hook_note: Some("Amp has no needs-input event: Overseer reports turn start and end only."),
        name: "Amp",
        bin: "amp",
        install: Install::Command("npm install -g --allow-scripts=@ampcode/cli @sourcegraph/amp"),
        models: Some(&[]),
        effort: Some((&["--mode", "{}"], &[("max", "ultra")])),
        resume: Some(&["threads", "continue", "{id}"]),
        cont: Some(&["threads", "continue", "--last"]),
        ..NONE
    },
    Agent {
        id: COPILOT,
        metered: true,
        hooks: Hooks::Native,
        auto_approve: Some(&["--allow-all"]),
        approval_overrides: &["--allow-all", "--allow-all-tools", "--yolo"],
        config: Some(ConfigDir {
            env: Some("COPILOT_HOME"),
            default: ".copilot",
        }),
        name: "Copilot CLI",
        bin: "copilot",
        install: Install::Command("npm install -g @github/copilot"),
        resume_verified: true,
        models: Some(&[
            "claude-sonnet-4.6",
            "claude-haiku-4.5",
            "claude-opus-4.7",
            "gpt-5.5",
            "gpt-5.4",
            "gpt-5.4-mini",
            "gpt-5.3-codex",
            "gpt-5-mini",
        ]),
        model_flag: Some("--model"),
        effort: Some((&["--effort", "{}"], &[("max", "xhigh")])),
        session: Some(&["--session-id={}"]),
        prompt: Some("-i"),
        resume: Some(&["{flags}", "--resume={id}"]),
        cont: Some(&["{flags}", "--continue"]),
        ..NONE
    },
    Agent {
        id: CURSOR,
        hooks: Hooks::Native,
        hook_note: Some("Cursor Agent fires only some hooks in the CLI; a missing turn start falls back to terminal activity."),
        hooks_need_cli: true,
        auto_approve: Some(&["--force"]),
        approval_overrides: &["--force", "-f", "--yolo"],
        config: Some(ConfigDir {
            env: None,
            default: ".cursor",
        }),
        name: "Cursor Agent",
        bin: "cursor-agent",
        install: Install::Command("curl https://cursor.com/install -fsS | bash"),
        verified: false,
        model_flag: Some("--model"),
        resume: Some(&["{flags}", "--resume", "{id}"]),
        cont: Some(&["resume"]),
        ..NONE
    },
    Agent {
        id: VIBE,
        transcript: Some(Transcript::Vibe),
        process: Some(Process::BinOrNative {
            bins: &["vibe", "vibe.exe", "vibe-rs", "vibe-rs.exe"],
        }),
        mcp: Mcp::Vibe,
        metered: true,
        hooks: Hooks::Native,
        hook_note: Some("Needs Mistral Vibe 3.0 or later. An interrupted turn fires no hook: the line stays busy until the next turn ends."),
        profile: ProfileKind::Vibe,
        auto_approve: Some(&["--auto-approve"]),
        approval_overrides: &[
            "--auto-approve",
            "--yolo",
            "--agent",
            "--approval-policy",
            "--smart-approve",
        ],
        config: Some(ConfigDir {
            env: Some("VIBE_HOME"),
            default: ".vibe",
        }),
        name: "Mistral Vibe",
        bin: "vibe",
        install: Install::Command("uv tool install mistral-vibe"),
        turns: true,
        models: Some(&[]),
        prompt: Some("--"),
        resume: Some(&["{flags}", "--resume", "{id}"]),
        cont: Some(&["{flags}", "--continue"]),
        ..NONE
    },
    Agent {
        id: PI,
        transcript: Some(Transcript::Pi),
        process: Some(Process::BinOrPackage {
            bin: "pi",
            package: "/@earendil-works/pi-coding-agent/",
        }),
        metered: true,
        hooks: Hooks::Plugin,
        hook_note: Some("Pi never asks before it runs a command or edits a file: it has no approval mode. Overseer starts it read-only when a task requires it."),
        effort_levels: AGY_EFFORTS,
        approval_overrides: &[
            "--tools",
            "-t",
            "--no-tools",
            "-nt",
            "--no-builtin-tools",
            "-nbt",
        ],
        config: Some(ConfigDir {
            env: Some("PI_CODING_AGENT_DIR"),
            default: ".pi/agent",
        }),
        name: "Pi",
        bin: "pi",
        install: Install::Command("npm install -g --ignore-scripts @earendil-works/pi-coding-agent"),
        turns: true,
        resume_verified: true,
        model_flag: Some("--model"),
        effort: Some((&["--thinking", "{}"], &[])),
        session: Some(&["--session-id", "{}"]),
        prompt: Some("--"),
        // Unlike --session, it never asks to copy a session of another folder, and also opens one without a message yet.
        resume: Some(&["{flags}", "--session-id", "{id}"]),
        cont: Some(&["{flags}", "--continue"]),
        ..NONE
    },
    Agent {
        id: MAKI,
        transcript: Some(Transcript::Maki),
        process: Some(Process::BinOrNative {
            bins: &["maki", "maki.exe"],
        }),
        metered: true,
        hooks: Hooks::Plugin,
        hook_note: Some("Maki edits files of the project without asking, and its own settings can allow more: Overseer cannot make it ask."),
        auto_approve: Some(&["--yolo"]),
        approval_overrides: &[
            "--yolo",
            "--dangerously-skip-permissions",
            "--allowed-tools",
            "--allowedTools",
        ],
        name: "Maki",
        bin: "maki",
        install: Install::Command("curl -fsSL https://maki.sh/install.sh | sh"),
        turns: true,
        resume_verified: true,
        model_flag: Some("-m"),
        session: Some(&["--session-id", "{}"]),
        prompt: Some("--"),
        resume: Some(&["{flags}", "--resume", "{id}"]),
        cont: Some(&["{flags}", "--continue"]),
        ..NONE
    },
    Agent {
        id: "shell",
        profile: ProfileKind::Shell,
        name: "Shell",
        models: Some(&[]),
        ..NONE
    },
];

pub fn get(id: &str) -> Option<&'static Agent> {
    AGENTS.iter().find(|a| a.id == id)
}

pub fn id_of(id: &str) -> &'static str {
    get(id).map(|a| a.id).unwrap_or("other")
}

pub fn config_dir(id: &str) -> std::path::PathBuf {
    get(id).and_then(Agent::config_dir).unwrap_or_default()
}

pub const SHELL: &str = "shell";

pub fn is_shell(id: &str) -> bool {
    id == SHELL
}

pub const CLAUDE: &str = "claude";
pub const CODEX: &str = "codex";
pub const GEMINI: &str = "gemini";
pub const VIBE: &str = "vibe";
pub const COPILOT: &str = "copilot";
pub const CURSOR: &str = "cursor";
pub const OPENCODE: &str = "opencode";
pub const AMP: &str = "amp";
pub const PI: &str = "pi";
pub const MAKI: &str = "maki";

pub const DEFAULT_ID: &str = CLAUDE;

pub fn default_agent() -> &'static Agent {
    get(DEFAULT_ID).unwrap_or(&AGENTS[0])
}

pub fn transcript_of(id: &str) -> Option<Transcript> {
    get(id).and_then(|a| a.transcript)
}

pub fn task_agent(id: &str) -> bool {
    get(id).is_some_and(Agent::coding)
}

pub(crate) fn base(arg: &str) -> &str {
    arg.rsplit(['/', '\\']).next().unwrap_or(arg)
}

pub fn runs_as(id: &str, arg: &str) -> bool {
    get(id)
        .and_then(|a| a.process)
        .is_some_and(|p| p.matches(arg))
}

pub fn of_launch_argv(argv: &[String]) -> Option<&'static Agent> {
    let first = argv.first().map(|a| base(a))?;
    AGENTS
        .iter()
        .find(|a| !a.bin.is_empty() && (first == a.bin || first == format!("{}.exe", a.bin)))
}

fn fill(parts: &[&str], v: &str) -> Vec<String> {
    parts.iter().map(|p| p.replace("{}", v)).collect()
}

pub struct Launch<'a> {
    pub model: &'a str,
    pub effort: &'a str,
    pub session: Option<&'a str>,
    pub prompt: Option<&'a str>,
    pub extra: &'a [String],
    pub auto_approve: bool,
}

const AUTO_APPROVE_KEY: &str = "agent.autoApprove.";

pub fn auto_approve_args(id: &str) -> Option<&'static [&'static str]> {
    get(id)?.auto_approve
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Level {
    ReadOnly,
    Ask,
    Permissive,
}

struct Hit {
    start: usize,
    len: usize,
    approval: bool,
    level: Option<Level>,
}

const STRIP_ONLY: &[(&str, &[&str])] = &[
    ("claude", &["--allowedTools", "--allowed-tools"]),
    ("gemini", &["--allowed-tools"]),
    ("copilot", &["--allow-tool"]),
];

fn takes_value(id: &str, name: &str) -> bool {
    match id {
        "claude" => name == "--permission-mode",
        "codex" => matches!(
            name,
            "--ask-for-approval" | "-a" | "--sandbox" | "-s" | "--config" | "-c"
        ),
        "gemini" => matches!(name, "--approval-mode" | "--approvalMode"),
        "agy" => name == "--mode",
        "vibe" => matches!(name, "--agent" | "--approval-policy"),
        PI => matches!(name, "--tools" | "-t"),
        MAKI => matches!(name, "--allowed-tools" | "--allowedTools"),
        _ => false,
    }
}

fn clean(v: &str) -> String {
    v.trim().trim_matches(['"', '\'']).to_ascii_lowercase()
}

fn codex_sandbox(v: &str) -> Option<Level> {
    (v == "read-only").then_some(Level::ReadOnly)
}

fn level_of(id: &str, name: &str, value: &str) -> Option<Level> {
    let v = clean(value);
    Some(match id {
        "claude" if name == "--permission-mode" => match v.as_str() {
            "plan" => Level::ReadOnly,
            "auto" | "bypasspermissions" => Level::Permissive,
            _ => Level::Ask,
        },
        "codex" => {
            if !takes_value(id, name) {
                return Some(Level::Permissive);
            }
            let (key, val) = match name {
                "-c" | "--config" => {
                    let (k, val) = value.split_once('=').unwrap_or((value, ""));
                    (clean(k), clean(val))
                }
                "-s" | "--sandbox" => ("sandbox_mode".to_string(), v),
                _ => ("approval_policy".to_string(), v),
            };
            if key == "sandbox_mode" {
                return codex_sandbox(&val);
            }
            if val == "never" {
                Level::Permissive
            } else {
                Level::Ask
            }
        }
        "gemini" if matches!(name, "--approval-mode" | "--approvalMode") => match v.as_str() {
            "plan" => Level::ReadOnly,
            "yolo" => Level::Permissive,
            _ => Level::Ask,
        },
        "agy" if name == "--mode" => match v.as_str() {
            "plan" => Level::ReadOnly,
            "auto" => Level::Permissive,
            _ => Level::Ask,
        },
        "vibe" if takes_value(id, name) => match v.as_str() {
            "plan" => Level::ReadOnly,
            "auto-approve" | "smart-approve" => Level::Permissive,
            _ => Level::Ask,
        },
        "claude" if name == "--allow-dangerously-skip-permissions" => Level::Ask,
        MAKI if takes_value(id, name) => return None,
        _ => Level::Permissive,
    })
}

/// The level of an agent that its flags alone decide, not each on its own.
fn whole_level(id: &str, extra: &[String]) -> Option<Level> {
    match id {
        PI if crate::pi::read_only(extra) => Some(Level::ReadOnly),
        PI => Some(Level::Permissive),
        MAKI if crate::maki::read_only(extra) => Some(Level::ReadOnly),
        _ => None,
    }
}

fn scan(id: &str, extra: &[String]) -> Vec<Hit> {
    let overrides = get(id).map_or(&[][..], |a| a.approval_overrides);
    let strip_only = STRIP_ONLY
        .iter()
        .find(|(a, _)| *a == id)
        .map_or(&[][..], |(_, f)| *f);
    let mut hits = vec![];
    let mut i = 0;
    while i < extra.len() {
        let arg = &extra[i];
        let attached = id == "codex"
            && arg.len() > 2
            && !arg.starts_with("--")
            && matches!(arg.get(..2), Some("-a" | "-s" | "-c"));
        let (name, inline) = if attached {
            (&arg[..2], Some(arg[2..].trim_start_matches('=')))
        } else {
            arg.split_once('=')
                .map_or((arg.as_str(), None), |(n, v)| (n, Some(v)))
        };
        let config = id == "codex" && matches!(name, "-c" | "--config");
        let sandbox = id == "codex" && matches!(name, "-s" | "--sandbox");
        if strip_only.contains(&name) {
            let mut len = 1;
            if inline.is_none() {
                while extra.get(i + len).is_some_and(|n| !n.starts_with('-')) {
                    len += 1;
                }
            }
            hits.push(Hit {
                start: i,
                len,
                approval: false,
                level: None,
            });
            i += len;
            continue;
        }
        if !(overrides.contains(&name) || config || sandbox) {
            i += 1;
            continue;
        }
        let mut len = 1;
        let value = match inline {
            Some(v) => Some(v.to_string()),
            None if takes_value(id, name) => extra
                .get(i + 1)
                .filter(|n| !n.starts_with('-'))
                .inspect(|_| len = 2)
                .cloned(),
            None => None,
        };
        let key = value
            .as_deref()
            .and_then(|v| v.split_once('=').map(|(k, _)| clean(k)));
        let relevant =
            !config || matches!(key.as_deref(), Some("approval_policy" | "sandbox_mode"));
        if relevant {
            let sandbox_only = sandbox || (config && key.as_deref() == Some("sandbox_mode"));
            hits.push(Hit {
                start: i,
                len,
                approval: !sandbox_only,
                level: level_of(id, name, value.as_deref().unwrap_or("")),
            });
        }
        i += len;
    }
    hits
}

pub fn auto_approve_flags(id: &str, extra: &[String]) -> Vec<String> {
    let Some(flags) = auto_approve_args(id) else {
        return vec![];
    };
    if scan(id, extra).iter().any(|h| h.approval) {
        vec![]
    } else {
        flags.iter().map(|f| (*f).to_string()).collect()
    }
}

fn strip(id: &str, extra: &[String], keep: Option<Level>) -> Vec<String> {
    let hits = scan(id, extra);
    extra
        .iter()
        .enumerate()
        .filter(|(i, _)| {
            !hits.iter().any(|h| {
                (h.start..h.start + h.len).contains(i)
                    && !keep.is_some_and(|k| h.level.is_some_and(|l| l <= k))
            })
        })
        .map(|(_, a)| a.clone())
        .collect()
}

pub fn without_approval_overrides(id: &str, extra: &[String]) -> Vec<String> {
    strip(id, extra, None)
}

pub fn capped_args(id: &str, extra: &[String], read_only: bool) -> Vec<String> {
    let mut kept = strip(id, extra, (!read_only).then_some(Level::ReadOnly));
    // The project's own extensions are code, which a reader must not run.
    if read_only && [PI, MAKI].contains(&id) {
        kept.retain(|a| {
            !["--approve", "-a", "--no-approve", "-na", "--trust"].contains(&a.as_str())
        });
    }
    kept
}

pub fn approval_level(id: &str, extra: &[String], auto: bool) -> Level {
    if let Some(level) = whole_level(id, extra) {
        return level;
    }
    let hits = scan(id, extra);
    let mut level = hits
        .iter()
        .filter(|h| h.approval)
        .filter_map(|h| h.level)
        .min()
        .unwrap_or(
            if auto && auto_approve_args(id).is_some() && !hits.iter().any(|h| h.approval) {
                Level::Permissive
            } else {
                Level::Ask
            },
        );
    if hits.iter().any(|h| h.level == Some(Level::ReadOnly)) {
        level = Level::ReadOnly;
    }
    level
}

pub fn explicit_level(id: &str, extra: &[String]) -> Option<Level> {
    if let Some(level) = whole_level(id, extra) {
        return Some(level);
    }
    let hits = scan(id, extra);
    let approval = hits.iter().filter(|h| h.approval).filter_map(|h| h.level);
    let level = approval.min();
    if hits.iter().any(|h| h.level == Some(Level::ReadOnly)) {
        return Some(Level::ReadOnly);
    }
    level
}

/// Why `id` cannot be held to reading in `project`, for one that has a read-only mode.
pub fn read_only_refusal(id: &str, project: &std::path::Path) -> Option<String> {
    let file =
        (id == MAKI).then(|| crate::maki::unasked(&crate::maki::config_dir(), project))??;
    Some(format!(
        "maki cannot run read-only: {} lets it use tools without asking, those of MCP servers included",
        file.display()
    ))
}

/// Whether the options an agent is about to start with still hold it to reading: an option before
/// them that lacks its value takes the next one.
pub fn holds_read_only(id: &str, extra: &[String]) -> Result<(), String> {
    match [PI, MAKI].contains(&id) && approval_level(id, extra, false) != Level::ReadOnly {
        true => Err(format!(
            "the options of the profile keep {id} from running read-only: {}",
            extra.join(" ")
        )),
        false => Ok(()),
    }
}

pub fn read_only_args(id: &str) -> Option<&'static [&'static str]> {
    match id {
        "claude" => Some(&["--permission-mode", "plan"]),
        "codex" => Some(&["--sandbox", "read-only", "--ask-for-approval", "on-request"]),
        "gemini" => Some(&["--approval-mode=plan"]),
        "agy" => Some(&["--mode=plan"]),
        PI => Some(crate::pi::READ_ONLY),
        MAKI => Some(crate::maki::READ_ONLY),
        _ => None,
    }
}

const NEUTRAL_PERMISSION_ENV: &[(&str, &str)] = &[("opencode", "OPENCODE_PERMISSION")];

pub fn asks_by_env(id: &str) -> bool {
    NEUTRAL_PERMISSION_ENV.iter().any(|(a, _)| *a == id)
}

pub fn capped_env(id: &str, env: Vec<(String, String)>) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = env
        .into_iter()
        .filter_map(|(k, v)| {
            if id == "opencode" && k == "OPENCODE_CONFIG_CONTENT" {
                let mut cfg: Value = serde_json::from_str(&v).ok()?;
                cfg.as_object_mut()?.remove("permission");
                return Some((k, cfg.to_string()));
            }
            Some((k, v))
        })
        .collect();
    for (agent, key) in NEUTRAL_PERMISSION_ENV {
        if *agent == id {
            out.retain(|(k, _)| k != key);
            out.push(((*key).to_string(), "{\"*\":\"ask\"}".to_string()));
        }
    }
    out
}

pub fn auto_approve_enabled(reg: &crate::registry::Registry, id: &str) -> Result<bool, String> {
    if auto_approve_args(id).is_none() {
        return Ok(false);
    }
    Ok(reg
        .get(&format!("{AUTO_APPROVE_KEY}{id}"))?
        .is_none_or(|value| value == "true"))
}

pub fn auto_approve_settings(reg: &crate::registry::Registry) -> Result<Value, String> {
    let mut settings = serde_json::Map::new();
    for agent in AGENTS {
        if auto_approve_args(agent.id).is_some() {
            settings.insert(
                agent.id.to_string(),
                json!(auto_approve_enabled(reg, agent.id)?),
            );
        }
    }
    Ok(json!({"autoApprove": settings}))
}

pub fn set_auto_approve(
    reg: &crate::registry::Registry,
    id: &str,
    enabled: bool,
) -> Result<(), String> {
    if auto_approve_args(id).is_none() {
        return Err(format!("auto approval is not configurable for agent {id}"));
    }
    reg.put(
        &format!("{AUTO_APPROVE_KEY}{id}"),
        if enabled { "true" } else { "false" },
    )
}

impl Agent {
    pub fn program(&self) -> String {
        if self.bin.is_empty() {
            crate::term::default_shell()
        } else {
            self.bin.to_string()
        }
    }

    pub fn efforts(&self) -> &'static [&'static str] {
        if self.effort.is_some() {
            self.effort_levels
        } else {
            &[]
        }
    }

    pub fn valid_efforts(&self) -> &'static [&'static str] {
        self.effort_levels
    }

    pub fn config_dir(&self) -> Option<std::path::PathBuf> {
        let c = self.config.as_ref()?;
        Some(match c.env {
            Some(var) => crate::env_dir(var, c.default),
            None => crate::home().join(c.default),
        })
    }

    pub fn default_config_dir(&self) -> Option<std::path::PathBuf> {
        Some(crate::home().join(self.config.as_ref()?.default))
    }

    pub fn flags(&self, model: &str, effort: &str) -> Vec<String> {
        let mut a = vec![];
        if let (Some(f), false) = (self.model_flag, model.is_empty()) {
            a.extend([f.to_string(), model.to_string()]);
        }
        if let (Some((parts, map)), false) = (self.effort, effort.is_empty()) {
            let e = map
                .iter()
                .find(|(k, _)| *k == effort)
                .map_or(effort, |(_, v)| v);
            a.extend(fill(parts, e));
        }
        a
    }

    pub fn mode_flags(&self, effort: &str, extra: &[String]) -> Vec<String> {
        let needs_embedded = self.embedded_daemon
            && (!effort.is_empty()
                || extra
                    .iter()
                    .any(|arg| matches!(arg.as_str(), "-c" | "--config")));
        if needs_embedded && !extra.iter().any(|arg| arg == "--no-daemon") {
            vec!["--no-daemon".to_string()]
        } else {
            vec![]
        }
    }

    pub fn launch(&self, l: &Launch) -> Vec<String> {
        let mut a = vec![self.program()];
        if self.bin.is_empty() {
            return a;
        }
        a.extend(self.mode_flags(l.effort, l.extra));
        a.extend(l.extra.iter().cloned());
        if l.auto_approve {
            a.extend(auto_approve_flags(self.id, l.extra));
        }
        if let (Some(parts), Some(s)) = (self.session, l.session) {
            a.extend(fill(parts, s));
        }
        a.extend(self.flags(l.model, l.effort));
        if let (Some(flag), Some(p)) = (self.prompt, l.prompt) {
            a.extend([flag.to_string(), prompt_word(self.id, p)]);
        }
        a
    }

    /// An id for a session to start, written the way the agent accepts it.
    pub fn new_session(&self) -> Result<String, String> {
        match self.id {
            MAKI => crate::maki::new_id(),
            _ => crate::sys::uuid(),
        }
    }

    /// What makes the agent use the configuration of a project in the worktree of a task, when the
    /// user already trusts that project: its own answer covers one folder only.
    pub fn trust_arg(
        &self,
        project: &std::path::Path,
        worktree: &std::path::Path,
    ) -> Option<&'static str> {
        let trusted = match self.id {
            VIBE => crate::vibe::trusts(&crate::vibe::home(), project),
            PI => crate::pi::trusts(&crate::pi::home(), project),
            MAKI => crate::maki::trusts(&crate::maki::state_dir(), project, worktree),
            _ => false,
        };
        trusted.then_some(match self.id {
            PI => "--approve",
            _ => "--trust",
        })
    }

    pub fn coding(&self) -> bool {
        !is_shell(self.id)
    }

    pub fn sessions(&self) -> bool {
        self.transcript.is_some()
    }

    pub fn polled(&self) -> bool {
        !self.sessions() && !self.bin.is_empty()
    }

    pub fn has_ids(&self) -> bool {
        self.sessions() || self.session.is_some()
    }

    pub fn resume_argv(&self, session_id: &str, flags: &[String]) -> Option<Vec<String>> {
        let begun = self.id != MAKI || crate::maki::begun(session_id);
        let tpl = if !begun {
            &["{flags}", "--session-id", "{id}"]
        } else if self.has_ids() {
            self.resume?
        } else {
            self.cont?
        };
        let mut a = vec![self.program()];
        for p in tpl {
            match *p {
                "{flags}" => a.extend(flags.iter().cloned()),
                p => a.push(p.replace("{id}", session_id)),
            }
        }
        Some(a)
    }

    fn to_json(&self, version: Option<&str>) -> Value {
        let mut v = json!({
            "id": self.id, "name": self.name, "installed": version.is_some(),
            "efforts": self.efforts(), "resume": self.resume.is_some() || self.cont.is_some(),
            "verified": self.verified, "sessions": self.sessions(), "turns": self.turns,
        });
        if let Some(ver) = version.filter(|v| !v.is_empty()) {
            v["version"] = json!(ver);
        }
        if let Some(m) = self.models {
            v["models"] = json!(m);
        }
        match self.install {
            Install::None => {}
            Install::Command(t) | Install::Manual(t) => v["install"] = json!(t),
        }
        if cfg!(unix) && self.install_cmd().is_some() {
            v["installable"] = json!(true);
        }
        v
    }

    pub fn install_cmd(&self) -> Option<&'static str> {
        match self.install {
            Install::Command(c) => Some(c),
            Install::None | Install::Manual(_) => None,
        }
    }
}

#[cfg(unix)]
pub fn install_argv(a: &Agent) -> Result<Vec<String>, String> {
    let cmd = a
        .install_cmd()
        .ok_or_else(|| format!("{} has no install command", a.name))?;
    Ok(vec![
        "/bin/sh".into(),
        "-c".into(),
        format!(
            "printf '%s\\r\\n\\r\\n' \"$1\"; {cmd}; s=$?; [ $s -eq 0 ] || printf '\\r\\n%s %s\\r\\n' \"$2\" \"$s\"; exit $s"
        ),
        "sh".into(),
        format!("$ {cmd}"),
        "Install failed with exit code".into(),
    ])
}

#[cfg(not(unix))]
pub fn install_argv(_: &Agent) -> Result<Vec<String>, String> {
    Err("installing agents from the app is not supported on this platform".into())
}

// A prompt that starts with a dash would be read as an option by most CLIs, and one that starts with @ as a file by Pi.
fn prompt_word(id: &str, p: &str) -> String {
    match p.starts_with('-') || id == PI && p.starts_with('@') {
        true => format!(" {p}"),
        false => p.to_string(),
    }
}

pub fn redact(argv: &[String], agent: &Agent, prompt: Option<&str>) -> Vec<String> {
    let (Some(flag), Some(p)) = (agent.prompt, prompt) else {
        return argv.to_vec();
    };
    let mut out = argv.to_vec();
    let p = prompt_word(agent.id, p);
    if let Some(i) = out.windows(2).position(|w| w[0] == flag && w[1] == p) {
        out[i + 1] = "<prompt>".into();
    }
    out
}

// Windows: std::process::Command only finds `<bin>.exe` on PATH, so an npm install (`claude.cmd`)
// went undetected while the terminal (portable-pty searches PATHEXT) still launched it.
pub fn on_path(bin: &str, path: &std::ffi::OsStr, exts: &str) -> Option<std::path::PathBuf> {
    std::env::split_paths(path).find_map(|dir| {
        exts.split(';')
            .filter(|e| !e.is_empty())
            .map(|e| dir.join(format!("{bin}{e}")))
            .find(|p| p.is_file())
    })
}

fn program(bin: &str) -> std::path::PathBuf {
    if cfg!(windows) {
        let path = std::ffi::OsString::from(crate::shellenv::path());
        let exts = std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into());
        if let Some(p) = on_path(bin, &path, &exts) {
            return p;
        }
    }
    bin.into()
}

pub fn version(bin: &str) -> Option<String> {
    version_within(bin, Duration::from_secs(5))
}

pub fn version_within(bin: &str, limit: Duration) -> Option<String> {
    let o = crate::exec::output_within(
        Command::new(program(bin))
            .arg("--version")
            .env("PATH", crate::shellenv::path()),
        limit,
    )
    .ok()?;
    let out = String::from_utf8_lossy(&o.stdout);
    o.status.success().then(|| {
        out.lines()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("")
            .trim()
            .chars()
            .take(80)
            .collect()
    })
}

type Detected = Vec<Option<String>>;

static CACHE: Mutex<Option<(Instant, String, Detected)>> = Mutex::new(None);

fn detect() -> Detected {
    let handles: Vec<_> = AGENTS
        .iter()
        .map(|a| {
            std::thread::spawn(move || {
                if a.bin.is_empty() {
                    Some(String::new())
                } else {
                    version(a.bin)
                }
            })
        })
        .collect();
    handles
        .into_iter()
        .map(|h| h.join().ok().flatten())
        .collect()
}

pub fn installed() -> Detected {
    let path = crate::shellenv::path();
    let mut g = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, p, d)) = g.as_ref() {
        if *p == path && at.elapsed() < Duration::from_secs(60) {
            return d.clone();
        }
    }
    let d = detect();
    *g = Some((Instant::now(), path, d.clone()));
    d
}

pub fn is_installed(a: &Agent) -> bool {
    AGENTS
        .iter()
        .position(|x| x.id == a.id)
        .and_then(|i| installed().get(i).cloned().flatten())
        .is_some()
}

pub fn list() -> Value {
    let d = installed();
    json!(AGENTS
        .iter()
        .zip(d.iter())
        .map(|(a, v)| a.to_json(v.as_deref()))
        .collect::<Vec<_>>())
}

pub fn rescan() -> Value {
    crate::shellenv::refresh();
    *CACHE.lock().unwrap_or_else(|e| e.into_inner()) = None;
    list()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_agent_with_a_read_only_mode_resumes_in_it() {
        for a in AGENTS.iter() {
            let Some(args) = read_only_args(a.id) else {
                continue;
            };
            let flags: Vec<String> = args.iter().map(|f| f.to_string()).collect();
            let argv = crate::resume_argv(a.id, "11111111-1111-4111-8111-111111111111", &flags);
            assert!(argv.windows(flags.len()).any(|w| w == flags), "{argv:?}");
        }
    }

    #[test]
    fn only_runnable_install_commands_are_installable() {
        let j = |id: &str| {
            list()
                .as_array()
                .unwrap()
                .iter()
                .find(|a| a["id"] == id)
                .cloned()
                .unwrap()
        };
        assert_eq!(j("codex")["installable"], cfg!(unix));
        assert!(j("agy")["installable"].is_null());
        assert_eq!(
            j("agy")["install"],
            "see https://antigravity.google/download"
        );
        assert!(j("shell")["installable"].is_null());
    }

    #[cfg(unix)]
    #[test]
    fn install_argv_wraps_the_command_and_exits_with_its_status() {
        let argv = install_argv(get("codex").unwrap()).unwrap();
        assert_eq!(argv[..2], ["/bin/sh", "-c"]);
        assert!(argv[2].contains("; npm install -g @openai/codex; s=$?;"));
        assert!(argv[2].ends_with("exit $s"));
        assert_eq!(argv[4], "$ npm install -g @openai/codex");
        assert!(install_argv(get("agy").unwrap()).is_err());
    }

    #[test]
    fn on_path_finds_a_cmd_shim_by_pathext() {
        let root = std::env::temp_dir().join(format!("ov-onpath-{}", std::process::id()));
        let (a, b) = (root.join("a"), root.join("b"));
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        std::fs::write(a.join("claude"), "").unwrap();
        std::fs::write(b.join("claude.cmd"), "").unwrap();
        let path = std::env::join_paths([&a, &b]).unwrap();
        assert_eq!(
            on_path("claude", &path, ".COM;.EXE;.BAT;.cmd"),
            Some(b.join("claude.cmd"))
        );
        std::fs::write(a.join("claude.exe"), "").unwrap();
        assert_eq!(
            on_path("claude", &path, ".exe;.cmd"),
            Some(a.join("claude.exe"))
        );
        assert_eq!(on_path("codex", &path, ".exe;.cmd"), None);
        assert_eq!(on_path("claude", &path, ""), None);
        let _ = std::fs::remove_dir_all(&root);
    }

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    fn launch(id: &str, model: &str, effort: &str, session: Option<&str>) -> Vec<String> {
        get(id).unwrap().launch(&Launch {
            model,
            effort,
            session,
            prompt: Some("do it"),
            extra: &[],
            auto_approve: false,
        })
    }

    #[test]
    fn launch_mapping() {
        assert_eq!(
            launch("claude", "opus", "max", Some("u1")),
            s(&[
                "claude",
                "--session-id",
                "u1",
                "--model",
                "opus",
                "--effort",
                "max"
            ])
        );
        assert_eq!(
            launch("codex", "", "max", None),
            s(&["codex", "--no-daemon", "-c", "model_reasoning_effort=xhigh"])
        );
        assert_eq!(
            launch("gemini", "gemini-2.5-pro", "high", Some("u2")),
            s(&[
                "gemini",
                "--session-id",
                "u2",
                "-m",
                "gemini-2.5-pro",
                "-i",
                "do it"
            ])
        );
        assert_eq!(
            launch("copilot", "gpt-5.2", "max", Some("u3")),
            s(&[
                "copilot",
                "--session-id=u3",
                "--model",
                "gpt-5.2",
                "--effort",
                "xhigh",
                "-i",
                "do it"
            ])
        );
        assert_eq!(
            launch("amp", "ignored", "max", None),
            s(&["amp", "--mode", "ultra"])
        );
        assert_eq!(
            launch("opencode", "anthropic/x", "low", None),
            s(&["opencode", "-m", "anthropic/x", "--prompt", "do it"])
        );
        assert_eq!(
            launch("agy", "", "high", None),
            s(&["agy", "--effort", "high", "-i", "do it"])
        );
        assert_eq!(launch("cursor", "", "high", None), s(&["cursor-agent"]));
        assert_eq!(
            launch("pi", "anthropic/x", "xhigh", Some("u4")),
            s(&[
                "pi",
                "--session-id",
                "u4",
                "--model",
                "anthropic/x",
                "--thinking",
                "xhigh",
                "--",
                "do it"
            ])
        );
        assert_eq!(
            launch("maki", "a/b", "high", Some("8Ym")),
            s(&["maki", "--session-id", "8Ym", "-m", "a/b", "--", "do it"])
        );
    }

    #[test]
    fn codex_config_override_selects_embedded_mode() {
        let extra = s(&["-c", "mcp_servers.overseer.args=[\"mcp\"]"]);
        let argv = get("codex").unwrap().launch(&Launch {
            model: "",
            effort: "",
            session: None,
            prompt: None,
            extra: &extra,
            auto_approve: false,
        });
        assert_eq!(
            argv,
            s(&[
                "codex",
                "--no-daemon",
                "-c",
                "mcp_servers.overseer.args=[\"mcp\"]",
            ])
        );
    }

    #[test]
    fn approval_overrides_are_stripped_with_their_value() {
        let args = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            without_approval_overrides(
                "codex",
                &args(&["--ask-for-approval", "never", "-m", "x", "--yolo"])
            ),
            args(&["-m", "x"])
        );
        assert_eq!(
            without_approval_overrides("gemini", &args(&["--approval-mode=yolo", "--foo"])),
            args(&["--foo"])
        );
        assert_eq!(
            without_approval_overrides("codex", &args(&["--ask-for-approval", "--foo"])),
            args(&["--foo"])
        );
    }

    #[test]
    fn auto_approval_uses_each_cli_native_mode() {
        let expected = [
            ("claude", &["--permission-mode", "auto"][..]),
            ("codex", &["--ask-for-approval", "never"][..]),
            ("gemini", &["--approval-mode=yolo"][..]),
            ("agy", &["--mode=auto"][..]),
            ("opencode", &["--auto"][..]),
            ("copilot", &["--allow-all"][..]),
            ("cursor", &["--force"][..]),
            ("maki", &["--yolo"][..]),
        ];
        for (id, flags) in expected {
            assert_eq!(auto_approve_args(id), Some(flags), "{id}");
            let argv = get(id).unwrap().launch(&Launch {
                model: "",
                effort: "",
                session: None,
                prompt: None,
                extra: &[],
                auto_approve: true,
            });
            assert!(
                argv.windows(flags.len()).any(|w| w == flags),
                "{id}: {argv:?}"
            );
        }
        assert_eq!(auto_approve_args("amp"), None);
        assert_eq!(auto_approve_args("pi"), None);
        assert_eq!(auto_approve_args("shell"), None);
    }

    #[test]
    fn explicit_approval_flags_in_extra_suppress_auto_approve() {
        let cases: [(&str, &[&str]); 9] = [
            ("claude", &["--permission-mode", "acceptEdits"]),
            ("claude", &["--permission-mode=plan"]),
            ("claude", &["--dangerously-skip-permissions"]),
            ("codex", &["-a", "on-request"]),
            ("codex", &["--ask-for-approval=untrusted"]),
            ("gemini", &["--approval-mode", "default"]),
            ("gemini", &["--yolo"]),
            ("agy", &["--mode", "ask"]),
            ("cursor", &["--force"]),
        ];
        for (id, extra) in cases {
            let extra: Vec<String> = extra.iter().map(|a| (*a).to_string()).collect();
            assert!(auto_approve_flags(id, &extra).is_empty(), "{id} {extra:?}");
            let argv = get(id).unwrap().launch(&Launch {
                model: "",
                effort: "",
                session: None,
                prompt: None,
                extra: &extra,
                auto_approve: true,
            });
            let n = auto_approve_args(id).unwrap()[0].split('=').next().unwrap();
            let count = argv
                .iter()
                .filter(|a| a.split('=').next() == Some(n))
                .count();
            assert!(count <= 1, "{id}: {argv:?}");
        }
        let unrelated = vec!["--verbose".to_string()];
        assert_eq!(
            auto_approve_flags("claude", &unrelated),
            vec!["--permission-mode".to_string(), "auto".to_string()]
        );
        assert!(auto_approve_flags("amp", &[]).is_empty());
    }

    #[test]
    fn resume_mapping() {
        let f = s(&["--model", "opus"]);
        let r = |id: &str| get(id).unwrap().resume_argv("S", &f);
        assert_eq!(
            r("claude").unwrap(),
            s(&["claude", "--model", "opus", "--resume", "S"])
        );
        assert_eq!(
            r("codex").unwrap(),
            s(&["codex", "resume", "--model", "opus", "S"])
        );
        assert_eq!(
            r("copilot").unwrap(),
            s(&["copilot", "--model", "opus", "--resume=S"])
        );
        assert_eq!(
            r("opencode").unwrap(),
            s(&["opencode", "--model", "opus", "--continue"])
        );
        assert_eq!(
            r("amp").unwrap(),
            s(&["amp", "threads", "continue", "--last"])
        );
        assert!(r("shell").is_none());
        assert_eq!(
            r("pi").unwrap(),
            s(&["pi", "--model", "opus", "--session-id", "S"])
        );
        assert_eq!(
            r("maki").unwrap(),
            s(&["maki", "--model", "opus", "--session-id", "S"]),
            "it wrote no message yet"
        );
    }

    #[test]
    fn a_prompt_is_never_read_as_an_option_or_a_file() {
        assert_eq!(prompt_word("pi", "@notes.md"), " @notes.md");
        assert_eq!(prompt_word("maki", "@notes.md"), "@notes.md");
        assert_eq!(prompt_word("maki", "--yolo"), " --yolo");
    }

    #[test]
    fn a_new_session_gets_an_id_its_agent_accepts() {
        assert_eq!(get("pi").unwrap().new_session().unwrap().len(), 36);
        let maki = get("maki").unwrap().new_session().unwrap();
        assert!(maki.bytes().all(|b| b.is_ascii_alphanumeric()));
    }

    #[test]
    fn redacts_prompt() {
        let a = get("gemini").unwrap();
        let argv = launch("gemini", "", "", None);
        assert_eq!(
            redact(&argv, a, Some("do it")),
            s(&["gemini", "-i", "<prompt>"])
        );
    }

    #[test]
    fn descriptor_tables_match_the_per_agent_behaviour() {
        let ids = |f: fn(&Agent) -> bool| -> Vec<&str> {
            AGENTS.iter().filter(|a| f(a)).map(|a| a.id).collect()
        };
        assert_eq!(
            ids(|a| a.coding()),
            [
                "claude", "codex", "gemini", "agy", "opencode", "amp", "copilot", "cursor", "vibe",
                "pi", "maki"
            ]
        );
        assert_eq!(ids(|a| a.positional_prompt), ["claude", "codex"]);
        assert_eq!(
            ids(|a| a.auto_approve.is_some()),
            ["claude", "codex", "gemini", "agy", "opencode", "copilot", "cursor", "vibe", "maki"]
        );
        assert_eq!(get("agy").unwrap().efforts(), AGY_EFFORTS);
        assert_eq!(get("claude").unwrap().efforts(), EFFORTS);
        assert!(get("opencode").unwrap().efforts().is_empty());
        assert_eq!(get("opencode").unwrap().valid_efforts(), EFFORTS);
        assert_eq!(get("agy").unwrap().valid_efforts(), AGY_EFFORTS);
        assert!(matches!(get("agy").unwrap().install, Install::Manual(_)));
        assert!(get("shell").unwrap().install_cmd().is_none());
    }

    #[test]
    fn predicates_name_the_agent_groups() {
        let ids = |f: fn(&Agent) -> bool| -> Vec<&str> {
            AGENTS.iter().filter(|a| f(a)).map(|a| a.id).collect()
        };
        assert_eq!(ids(|a| !a.coding()), ["shell"]);
        assert_eq!(
            ids(Agent::sessions),
            ["claude", "codex", "gemini", "vibe", "pi", "maki"]
        );
        assert_eq!(
            ids(Agent::polled),
            ["agy", "opencode", "amp", "copilot", "cursor"]
        );
        assert!(is_shell("shell") && !is_shell("claude") && !is_shell("nope"));
        assert!(task_agent("claude") && !task_agent("shell") && !task_agent("nope"));
    }

    #[test]
    fn capability_enums_name_every_agent_explicitly() {
        let t = |id: &str| get(id).unwrap();
        let kinds: Vec<_> = AGENTS.iter().filter_map(|a| a.transcript).collect();
        assert_eq!(
            kinds,
            [
                Transcript::Claude,
                Transcript::Codex,
                Transcript::Gemini,
                Transcript::Vibe,
                Transcript::Pi,
                Transcript::Maki
            ]
        );
        let metered: Vec<_> = AGENTS.iter().filter(|a| a.metered).map(|a| a.id).collect();
        assert_eq!(
            metered,
            ["claude", "codex", "gemini", "agy", "opencode", "copilot", "vibe", "pi", "maki"]
        );
        assert_eq!(t("claude").mcp, Mcp::Claude);
        assert_eq!(t("codex").mcp, Mcp::Codex);
        assert_eq!(t("vibe").mcp, Mcp::Vibe);
        assert_eq!(t("gemini").mcp, Mcp::None);
        assert_eq!(t("claude").repair, Repair::Claude);
        assert_eq!(t("codex").repair, Repair::Codex);
        assert_eq!(t("vibe").repair, Repair::None);
        assert_eq!(t("agy").profile, ProfileKind::MarkdownSubagents);
        assert_eq!(t("gemini").profile, ProfileKind::MarkdownSubagents);
        assert_eq!(t("shell").profile, ProfileKind::Shell);
        assert_eq!(t("copilot").profile, ProfileKind::Plain);
        let start: Vec<_> = AGENTS
            .iter()
            .filter(|a| a.start_args)
            .map(|a| a.id)
            .collect();
        assert_eq!(start, ["claude"]);
        assert_eq!(default_agent().id, DEFAULT_ID);
        assert_eq!(transcript_of("vibe"), Some(Transcript::Vibe));
        assert_eq!(transcript_of("cursor"), None);
        assert_eq!(transcript_of("nope"), None);
    }

    #[test]
    fn config_dirs_come_from_the_descriptor() {
        for id in ["claude", "codex", "gemini", "copilot", "vibe", "cursor"] {
            assert!(config_dir(id).starts_with(crate::home()), "{id}");
        }
        assert!(config_dir("gemini").ends_with(".gemini"));
        assert!(config_dir("opencode").as_os_str().is_empty());
        assert_eq!(
            get("claude").unwrap().default_config_dir(),
            Some(crate::home().join(".claude"))
        );
    }

    #[test]
    fn launch_binary_and_running_process_rules_side_by_side() {
        let table: &[(&str, Option<&str>, Option<&str>)] = &[
            ("/usr/bin/claude", Some("claude"), Some("claude")),
            ("claude.exe", Some("claude"), Some("claude")),
            ("/opt/claude-code/cli.js", None, Some("claude")),
            ("/usr/bin/codex", Some("codex"), Some("codex")),
            ("codex.exe", Some("codex"), None),
            ("/x/bin/codex.js", None, Some("codex")),
            ("C:\\bin\\codex", Some("codex"), None),
            ("/usr/bin/gemini", Some("gemini"), Some("gemini")),
            ("gemini.exe", Some("gemini"), None),
            ("/x/@google/gemini-cli/dist/index.js", None, Some("gemini")),
            ("/home/u/.local/bin/vibe", Some("vibe"), Some("vibe")),
            ("vibe.exe", Some("vibe"), Some("vibe")),
            ("C:\\bin\\vibe", Some("vibe"), Some("vibe")),
            ("/x/site-packages/vibe/_bin/vibe-rs", None, Some("vibe")),
            ("vibe-rs.exe", None, Some("vibe")),
            ("/usr/bin/cursor-agent", Some("cursor"), None),
            ("/usr/bin/pi", Some("pi"), Some("pi")),
            (
                "/x/@earendil-works/pi-coding-agent/dist/cli.js",
                None,
                Some("pi"),
            ),
            ("maki.exe", Some("maki"), Some("maki")),
            ("pip", None, None),
            ("gemini-helper", None, None),
            ("vibe-app-server", None, None),
            ("/usr/bin/vibes", None, None),
            ("bash", None, None),
        ];
        for (arg, launch, running) in table {
            let launch_id = of_launch_argv(&s(&[arg])).map(|a| a.id);
            let running_id = [CLAUDE, CODEX, GEMINI, VIBE, PI, MAKI]
                .into_iter()
                .find(|id| runs_as(id, arg));
            assert_eq!(launch_id, *launch, "launch {arg}");
            assert_eq!(running_id, *running, "running {arg}");
        }
    }

    #[test]
    fn argv_detection() {
        assert_eq!(
            of_launch_argv(&s(&["/usr/bin/cursor-agent"])).map(|a| a.id),
            Some("cursor")
        );
        assert_eq!(
            of_launch_argv(&s(&["gemini", "-i", "x"])).map(|a| a.id),
            Some("gemini")
        );
        assert!(of_launch_argv(&s(&["bash"])).is_none());
        assert_eq!(id_of("nope"), "other");
        assert!(!task_agent("shell"));
    }
}

#[cfg(test)]
mod cap_tests {
    use super::*;

    fn args(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn levels_come_from_every_equivalent_switch() {
        let cases: &[(&str, &[&str], bool, Level)] = &[
            (
                "claude",
                &["--permission-mode", "acceptEdits"],
                true,
                Level::Ask,
            ),
            (
                "claude",
                &["--permission-mode", "dontAsk"],
                true,
                Level::Ask,
            ),
            (
                "claude",
                &["--allow-dangerously-skip-permissions"],
                true,
                Level::Ask,
            ),
            ("gemini", &["--approval-mode=auto_edit"], true, Level::Ask),
            (
                "gemini",
                &["--approvalMode", "yolo"],
                false,
                Level::Permissive,
            ),
            ("codex", &["-anever"], false, Level::Permissive),
            ("codex", &["-sread-only"], false, Level::ReadOnly),
            ("codex", &["--approve-for-me"], false, Level::Permissive),
            (
                "codex",
                &["-c", "approval_policy=\"never\""],
                false,
                Level::Permissive,
            ),
            ("codex", &["--full-auto"], false, Level::Permissive),
            ("codex", &["-a", "on-request"], true, Level::Ask),
            ("codex", &["-s", "read-only"], true, Level::ReadOnly),
            (
                "codex",
                &["-c", "sandbox_mode=read-only"],
                false,
                Level::ReadOnly,
            ),
            ("codex", &["-c", "model=x"], false, Level::Ask),
            ("codex", &["-s", "workspace-write"], true, Level::Permissive),
            (
                "claude",
                &["--permission-mode", "bypassPermissions"],
                false,
                Level::Permissive,
            ),
            ("claude", &["--permission-mode=plan"], true, Level::ReadOnly),
            (
                "claude",
                &["--permission-mode", "default"],
                true,
                Level::Ask,
            ),
            ("gemini", &["--yolo"], false, Level::Permissive),
            (
                "gemini",
                &["--approval-mode", "plan"],
                false,
                Level::ReadOnly,
            ),
            (
                "agy",
                &["--dangerously-skip-permissions"],
                false,
                Level::Permissive,
            ),
            ("opencode", &[], true, Level::Permissive),
            ("pi", &[], false, Level::Permissive),
            ("pi", &["--tools", "read"], false, Level::Permissive),
            ("pi", crate::pi::READ_ONLY, true, Level::ReadOnly),
            ("maki", &[], false, Level::Ask),
            ("maki", &[], true, Level::Permissive),
            ("maki", &["--yolo"], false, Level::Permissive),
            ("maki", crate::maki::READ_ONLY, true, Level::ReadOnly),
            ("maki", &["--allowed-tools=bash"], false, Level::Ask),
        ];
        for &(id, a, auto, want) in cases {
            assert_eq!(approval_level(id, &args(a), auto), want, "{id} {a:?}");
        }
    }

    #[test]
    fn strip_removes_config_sandbox_and_tool_allowlists_but_keeps_the_rest() {
        assert_eq!(
            without_approval_overrides(
                "codex",
                &args(&[
                    "-c",
                    "approval_policy=never",
                    "-c",
                    "model=x",
                    "-s",
                    "danger-full-access",
                    "--full-auto"
                ])
            ),
            args(&["-c", "model=x"])
        );
        assert_eq!(
            without_approval_overrides(
                "claude",
                &args(&["--allowedTools", "Bash", "Edit", "--model", "x"])
            ),
            args(&["--model", "x"])
        );
        assert_eq!(
            without_approval_overrides(
                "codex",
                &args(&["--config=sandbox_mode=read-only", "-m", "y"])
            ),
            args(&["-m", "y"])
        );
    }

    #[test]
    fn an_ask_cap_keeps_stricter_flags_and_a_read_only_cap_keeps_none() {
        let a = args(&[
            "--permission-mode",
            "plan",
            "--dangerously-skip-permissions",
            "--model",
            "x",
        ]);
        assert_eq!(
            capped_args("claude", &a, false),
            args(&["--permission-mode", "plan", "--model", "x"])
        );
        assert_eq!(capped_args("claude", &a, true), args(&["--model", "x"]));
        assert_eq!(
            capped_args(
                "codex",
                &args(&["-anever", "-capproval_policy=never", "-m", "y"]),
                false
            ),
            args(&["-m", "y"])
        );
    }

    #[test]
    fn an_ask_cap_keeps_a_read_only_flag_and_drops_the_rest() {
        let a = args(&[
            "--permission-mode",
            "plan",
            "--dangerously-skip-permissions",
            "--model",
            "x",
        ]);
        assert_eq!(
            capped_args("claude", &a, false),
            args(&["--permission-mode", "plan", "--model", "x"])
        );
        assert_eq!(capped_args("claude", &a, true), args(&["--model", "x"]));
        assert_eq!(
            capped_args(
                "codex",
                &args(&["-anever", "-capproval_policy=never", "-m", "y"]),
                false
            ),
            args(&["-m", "y"])
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_slow_version_is_waited_for_up_to_the_limit() {
        let bin = std::env::temp_dir().join(format!("slow-version-{}", std::process::id()));
        // Written by another process: a child forked meanwhile by another test would hold the file open and fail its start.
        let made = Command::new("/bin/sh")
            .args([
                "-c",
                "printf '#!/bin/sh\\nsleep 0.3\\necho 1.2\\n' > \"$1\" && chmod 755 \"$1\"",
                "sh",
            ])
            .arg(&bin)
            .status()
            .unwrap();
        assert!(made.success());
        let ask = |ms| version_within(bin.to_str().unwrap(), Duration::from_millis(ms));
        assert_eq!((ask(100), ask(15_000)), (None, Some("1.2".to_string())));
        std::fs::remove_file(&bin).unwrap();
    }

    #[test]
    fn multibyte_codex_args_never_panic_the_scan() {
        for a in ["/été", "日本語", "–yolo", "où"] {
            let v = args(&["--cd", a]);
            assert_eq!(without_approval_overrides("codex", &v), v);
            assert_eq!(approval_level("codex", &v, false), Level::Ask);
        }
    }

    #[test]
    fn a_sandbox_flag_alone_keeps_auto_approval_but_a_policy_does_not() {
        assert!(!auto_approve_flags("codex", &args(&["--sandbox", "workspace-write"])).is_empty());
        assert!(
            auto_approve_flags("codex", &args(&["-c", "approval_policy=untrusted"])).is_empty()
        );
        assert!(!auto_approve_flags("claude", &args(&["--allowedTools", "Bash"])).is_empty());
    }

    #[test]
    fn read_only_modes_exist_only_where_the_cli_has_one() {
        for id in ["claude", "codex", "gemini", "agy", "pi", "maki"] {
            assert!(read_only_args(id).is_some(), "{id}");
        }
        for id in ["opencode", "copilot", "cursor", "vibe", "amp"] {
            assert!(read_only_args(id).is_none(), "{id}");
        }
    }

    #[test]
    fn a_capped_opencode_loses_its_permission_grants() {
        let env = capped_env(
            "opencode",
            vec![(
                "OPENCODE_CONFIG_CONTENT".into(),
                r#"{"model":"a","permission":{"bash":"allow"}}"#.into(),
            )],
        );
        let cfg = env
            .iter()
            .find(|(k, _)| k == "OPENCODE_CONFIG_CONTENT")
            .unwrap();
        assert!(!cfg.1.contains("permission") && cfg.1.contains("model"));
        assert!(env
            .iter()
            .any(|(k, v)| k == "OPENCODE_PERMISSION" && v.contains("ask")));
        assert!(capped_env("claude", vec![]).is_empty());
    }
}
