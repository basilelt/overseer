use crate::follow::{millis, Digest, Follow};
use crate::pi::{Session, Turn};
use crate::scanner::unreadable;
use serde_json::Value;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

pub const READ_ONLY: &[&str] = &[
    "--allowed-tools",
    "read,list,glob,grep,index,todo_write,question",
];

const KEPT_ALONE: &[&str] = &[
    "--no-commands",
    "--no-plugins",
    "--no-jit",
    "--yolo",
    "--dangerously-skip-permissions",
    "--trust",
];

const KEPT_WITH_VALUE: &[&str] = &[
    "-m",
    "--model",
    "--allowed-tools",
    "--allowedTools",
    "--disallowed-tools",
    "--disallowedTools",
    "--max-turns",
    "--max-budget-usd",
    "--system-prompt",
    "--append-system-prompt",
    "--background-timeout",
];

const OTHER_WITH_VALUE: &[&str] = &[
    "--image",
    "--output-format",
    "--input-format",
    "--permission-mode",
    "--session-id",
    "-r",
    "--resume",
    "-s",
    "--session",
];

const COMMANDS: &[&str] = &[
    "auth", "models", "session", "usage", "index", "mcp", "update", "rollback", "acp", "prompt",
    "migrate", "trust", "help",
];

fn dir(var: &str, default: &str) -> PathBuf {
    if cfg!(windows) {
        if let Some(d) = std::env::var_os("APPDATA").filter(|v| !v.is_empty()) {
            return PathBuf::from(d).join("maki");
        }
    }
    crate::env_dir(var, default).join("maki")
}

pub fn config_dir() -> PathBuf {
    dir("XDG_CONFIG_HOME", ".config")
}

pub fn state_dir() -> PathBuf {
    dir("XDG_STATE_HOME", ".local/state")
}

fn root(state: &Path) -> PathBuf {
    state.join("sessions")
}

/// The options to start a session again with, without a prompt or the session itself.
pub fn launch_flags(args: &[String]) -> Vec<String> {
    crate::procs::kept_options(args, KEPT_ALONE, KEPT_WITH_VALUE, OTHER_WITH_VALUE)
}

pub fn read_only(args: &[String]) -> bool {
    let given = crate::procs::options(args, &[KEPT_WITH_VALUE, OTHER_WITH_VALUE]);
    let named = |a: &str, b: &str| -> Vec<Option<&str>> {
        let same = given.iter().filter(|o| o.0 == a || o.0 == b);
        same.map(|o| o.1).collect()
    };
    let reads: Vec<&str> = READ_ONLY[1].split(',').collect();
    let only_reads = |l: &str| l.split(',').all(|t| reads.contains(&t.trim()));
    let lists = named("--allowed-tools", "--allowedTools");
    named("--yolo", "--dangerously-skip-permissions").is_empty()
        && !lists.is_empty()
        && lists.iter().all(|l| l.is_some_and(only_reads))
}

fn lua_files(dir: &Path, depth: u32, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.extension().is_some_and(|x| x == "lua") {
            out.push(p);
        } else if depth > 0 && p.is_dir() {
            lua_files(&p, depth - 1, out);
        }
    }
}

/// The settings that let Maki use a tool of an MCP server without asking, whatever tools it was
/// started with: its list of tools leaves out those of MCP servers.
pub fn unasked(config: &Path, project: &Path) -> Option<PathBuf> {
    let own = project.join(".maki");
    let mut scripts = vec![];
    lua_files(config, 3, &mut scripts);
    lua_files(&own, 3, &mut scripts);
    let bytes = |p: &Path| match std::fs::read(p) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some(String::new()),
        r => r.ok().map(|b| String::from_utf8_lossy(&b).into_owned()),
    };
    let dense = |line: &str| line.split_whitespace().collect::<String>();
    let yolo = |text: &str| {
        text.lines().map(dense).any(|l| {
            let code = l.split("--").next().unwrap_or("");
            code.contains("always_yolo") && !code.contains("always_yolo=false")
        })
    };
    let open = |text: &str| {
        text.lines().map(dense).any(|l| {
            let allows = |v: &str| v.starts_with("\"allow\"") || v.starts_with("'allow'");
            l.split_once("default=").is_some_and(|(_, v)| allows(v))
                || l.starts_with("[\"*\"]")
                || l.starts_with("['*']")
        })
    };
    scripts
        .into_iter()
        .find(|p| bytes(p).is_none_or(|t| yolo(&t)))
        .or_else(|| {
            [
                config.join("permissions.toml"),
                own.join("permissions.toml"),
            ]
            .into_iter()
            .find(|p| bytes(p).is_none_or(|t| open(&t)))
        })
}

pub fn is_session(argv: &[String]) -> bool {
    let Some((bin, args)) = crate::bind::command(argv).split_first() else {
        return false;
    };
    let mut skip = false;
    let first = args.iter().take_while(|a| *a != "--").find(|a| {
        let value = std::mem::take(&mut skip);
        skip = !value
            && (KEPT_WITH_VALUE.contains(&a.as_str()) || OTHER_WITH_VALUE.contains(&a.as_str()));
        !value && !a.starts_with('-')
    });
    crate::agents::runs_as(crate::agents::MAKI, bin)
        && !first.is_some_and(|f| COMMANDS.contains(&f.as_str()))
}

pub fn headless(argv: &[String]) -> bool {
    argv.iter()
        .take_while(|a| *a != "--")
        .any(|a| a == "-p" || a == "--print" || a.starts_with("--input-format"))
}

fn base58(bytes: &[u8]) -> String {
    const ALPHABET: &[u8] = b"123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz";
    let mut digits: Vec<u8> = vec![];
    for b in bytes {
        let mut carry = *b as u32;
        for d in digits.iter_mut() {
            carry += (*d as u32) << 8;
            *d = (carry % 58) as u8;
            carry /= 58;
        }
        while carry > 0 {
            digits.push((carry % 58) as u8);
            carry /= 58;
        }
    }
    let zeros = bytes.iter().take_while(|b| **b == 0).count();
    digits.resize(digits.len() + zeros, 0);
    let text = digits.iter().rev().map(|d| ALPHABET[*d as usize] as char);
    text.collect()
}

/// A session id the way Maki writes it. It always holds a digit, which tells it from a word.
pub fn new_id() -> Result<String, String> {
    loop {
        let uuid = crate::sys::uuid()?.replace('-', "");
        let bytes: Vec<u8> = (0..uuid.len() / 2)
            .filter_map(|i| u8::from_str_radix(&uuid[2 * i..2 * i + 2], 16).ok())
            .collect();
        let id = base58(&bytes);
        if id.bytes().any(|b| b.is_ascii_digit()) {
            return Ok(id);
        }
    }
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_alphanumeric())
}

pub fn find(state: &Path, id: &str) -> Option<PathBuf> {
    let file = root(state).join(format!("{id}.jsonl"));
    (valid_id(id) && file.is_file()).then_some(file)
}

/// Whether Maki wrote the session: it opens one that has no message yet only as a new one.
pub fn begun(id: &str) -> bool {
    find(&state_dir(), id).is_some()
}

/// Whether the user trusts `project`, with every kind of file of `worktree` that Maki asks about.
pub fn trusts(state: &Path, project: &Path, worktree: &Path) -> bool {
    let known: Value = std::fs::read(state.join("trusted-folders.json"))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    let dir = std::fs::canonicalize(project).unwrap_or_else(|_| project.into());
    let folders = known["folders"].as_array().into_iter().flatten();
    let entry = folders.filter(|f| f["path"].as_str().is_some_and(|p| Path::new(p) == dir));
    let named = |f: &Value, file: &str| {
        let files = f["files"].as_array().into_iter().flatten();
        files
            .filter_map(Value::as_str)
            .any(|n| n.trim_start_matches(".maki/") == file)
    };
    let gated = [".env", "permissions.toml", "init.lua", "mcp.toml"];
    let there = |file: &&str| worktree.join(".maki").join(file).exists();
    entry
        .into_iter()
        .any(|f| gated.iter().filter(|g| there(g)).all(|g| named(f, g)))
}

/// What each request of a session used, sub-agents included. `file` is the one of the session.
pub fn ledger(file: &Path) -> PathBuf {
    let dir = file.parent().unwrap_or(Path::new("")).join("usage");
    dir.join(file.file_name().unwrap_or_default())
}

pub fn ledgers(state: &Path) -> Vec<PathBuf> {
    let Ok(rd) = std::fs::read_dir(root(state).join("usage")) else {
        return vec![];
    };
    rd.flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "jsonl"))
        .collect()
}

#[derive(Clone, Default)]
struct Kept {
    id: Option<String>,
    cwd: Option<String>,
    started_ms: Option<i64>,
    first: Option<String>,
    title: Option<String>,
    turn: Option<Turn>,
}

/// Messages Maki writes for the model, not what someone said.
pub fn hidden(message: &Value) -> bool {
    let turn = message["kind"].is_null() || message["kind"] == "turn";
    !turn || message["display_text"] == ""
}

impl Digest for Kept {
    fn begun(&self) -> bool {
        self.first.is_some()
    }

    fn line(&mut self, line: &[u8]) {
        let kinds = ["\"t\":\"header\"", "\"t\":\"msg\"", "\"t\":\"meta\""];
        let start = &line[..line.len().min(32)];
        let is = |k: &&str| start.windows(k.len()).any(|w| w == k.as_bytes());
        if !kinds.iter().any(is) {
            return;
        }
        let Ok(v) = serde_json::from_slice::<Value>(line) else {
            return;
        };
        match v["t"].as_str() {
            Some("header") => {
                self.id = v["id"].as_str().map(str::to_string);
                self.cwd = v["cwd"].as_str().map(str::to_string);
                self.started_ms = v["created_at"].as_i64().map(|s| s * 1000);
            }
            Some("meta") => {
                let title = v["title"].as_str().and_then(crate::naming::clean_typed);
                self.title = title.or(self.title.take());
            }
            Some("msg") if !hidden(&v["d"]) => {
                let parts = || v["d"]["content"].as_array().into_iter().flatten();
                let user = v["d"]["role"] == "user";
                if user && self.first.is_none() {
                    let (text, _) = crate::chat::said(&v["d"]["content"], true);
                    self.first = crate::naming::clean_typed(&text);
                }
                self.turn = Some(Turn {
                    running: user || parts().any(|c| c["type"] == "tool_use"),
                    at_ms: v["d"]["created_at"].as_i64().unwrap_or(0),
                });
            }
            _ => {}
        }
    }
}

static FILES: Follow<Kept> = Follow::new();

pub fn sessions(state: &Path) -> Vec<Session> {
    let root = root(state);
    let entries = match std::fs::read_dir(&root) {
        Ok(rd) => rd.flatten(),
        Err(e) => {
            unreadable(crate::agents::MAKI, &e);
            return vec![];
        }
    };
    let mut out = vec![];
    for e in entries {
        let path = e.path();
        if path.extension().is_none_or(|x| x != "jsonl") {
            continue;
        }
        let m = match e.metadata() {
            Ok(m) if m.is_file() => m,
            Ok(_) => continue,
            Err(e) => {
                unreadable(crate::agents::MAKI, &e);
                continue;
            }
        };
        let mtime = millis(&m);
        let Some(k) = FILES.read(&path, &m, mtime) else {
            continue;
        };
        let Some(id) = k.id.filter(|i| valid_id(i)) else {
            continue;
        };
        out.push(Session {
            id,
            cwd: k.cwd.filter(|c| !c.is_empty()),
            started_ms: k.started_ms,
            activity_ms: mtime,
            path,
            title: k.title.or(k.first),
            turn: k.turn,
        });
    }
    let seen: HashSet<PathBuf> = out.iter().map(|s| s.path.clone()).collect();
    FILES.retain(&root, |p| seen.contains(p));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> Vec<String> {
        s.split_whitespace().map(str::to_string).collect()
    }

    #[test]
    fn ids_are_written_as_maki_writes_them() {
        let uuid = |s: &str| -> Vec<u8> {
            let h = s.replace('-', "");
            let byte = |i: usize| u8::from_str_radix(&h[2 * i..2 * i + 2], 16).unwrap();
            (0..16).map(byte).collect()
        };
        assert_eq!(
            base58(&uuid("3d1f7a52-1c1e-4b7a-9d3e-0a1b2c3d4e5f")),
            "8YmYUAC5GgQ5YsDDPP1TMG"
        );
        assert_eq!(base58(&[0, 0, 1]), "112");
        for _ in 0..200 {
            let id = new_id().unwrap();
            assert!(valid_id(&id) && id.bytes().any(|b| b.is_ascii_digit()));
        }
    }

    #[test]
    fn a_session_starts_again_with_its_limits_but_without_its_prompt() {
        for (args, want) in [
            ("-m a/b --yolo fix it", "-m a/b --yolo"),
            ("--allowed-tools read -r 8Ym fix", "--allowed-tools read"),
            (
                "--allowed-tools=read --session-id=x",
                "--allowed-tools=read",
            ),
            ("-c --trust -- --yolo", "--trust"),
            ("-p --image a.png hello", ""),
        ] {
            assert_eq!(launch_flags(&v(args)), v(want), "{args}");
        }
    }

    #[test]
    fn only_a_list_of_reading_tools_is_read_only() {
        for (args, want) in [
            ("--allowed-tools read,grep", true),
            ("--allowed-tools=read", true),
            ("--allowed-tools read,bash", false),
            ("--allowed-tools read --allowed-tools bash", false),
            ("--allowed-tools read --yolo", false),
            ("-- --allowed-tools read", false),
            ("--append-system-prompt --allowed-tools read", false),
            ("--append-system-prompt --yolo --allowed-tools read", true),
            ("--allowed-tools", false),
            ("", false),
        ] {
            assert_eq!(read_only(&v(args)), want, "{args}");
        }
        assert!(read_only(&v(&READ_ONLY.join(" "))));
    }

    #[test]
    fn a_command_of_maki_is_not_a_session() {
        for (argv, session, alone) in [
            ("maki", true, false),
            ("/usr/bin/maki -m a/b", true, false),
            ("maki -m usage fix", true, false),
            ("maki acp", false, false),
            ("maki --yolo acp", false, false),
            ("maki update", false, false),
            ("/bin/sh /opt/bin/maki --yolo", true, false),
            ("vim maki", false, false),
            ("maki -- acp", true, false),
            ("maki -p hello", true, true),
            ("maki -- -p", true, false),
            ("makise", false, false),
        ] {
            assert_eq!(is_session(&v(argv)), session, "{argv}");
            assert_eq!(headless(&v(argv)), alone, "{argv}");
        }
    }

    #[test]
    fn settings_that_let_every_tool_run_are_found() {
        let d = std::env::temp_dir().join(format!("ov-maki-open-{}", std::process::id()));
        let (config, project) = (d.join("config"), d.join("project"));
        for (file, text, open) in [
            (
                "config/init.lua",
                "maki.setup({ always_yolo = true })",
                true,
            ),
            (
                "config/init.lua",
                "maki.setup({ always_yolo = false })",
                false,
            ),
            ("config/init.lua", "-- always_yolo = true", false),
            ("config/lua/mine.lua", "return { always_yolo = on }", true),
            (
                "project/.maki/init.lua",
                "maki.setup({always_yolo=true})",
                true,
            ),
            ("config/permissions.toml", "default = \"allow\"", true),
            (
                "config/permissions.toml",
                "[mcp]\ndocs = { default = 'allow' }",
                true,
            ),
            ("config/permissions.toml", "[\"*\"]\nallow = [\"*\"]", true),
            (
                "config/permissions.toml",
                "[bash]\nallow = [\"cargo *\"]",
                false,
            ),
            ("project/.maki/permissions.toml", "default=\"allow\"", true),
        ] {
            let _ = std::fs::remove_dir_all(&d);
            let p = d.join(file);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            assert_eq!(unasked(&config, &project), None);
            std::fs::write(&p, text).unwrap();
            assert_eq!(unasked(&config, &project), open.then_some(p), "{text}");
        }
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_title_in_any_alphabet_is_read() {
        for title in [
            "Répare l'écran",
            "修复登录页面",
            "Исправить вход",
            "a🎉🎉🎉🎉",
        ] {
            for pad in ["", "a", "ab", "abc"] {
                let title = format!("{pad}{title}");
                let mut k = Kept::default();
                k.line(format!("{{\"t\":\"meta\",\"title\":\"{title}\"}}").as_bytes());
                assert_eq!(k.title, Some(title));
            }
        }
    }

    #[test]
    fn trust_covers_only_the_kinds_of_files_the_user_saw() {
        let d = std::env::temp_dir().join(format!("ov-maki-trust-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let (app, tree) = (d.join("app"), d.join("tree"));
        std::fs::create_dir_all(&app).unwrap();
        std::fs::create_dir_all(tree.join(".maki")).unwrap();
        assert!(!trusts(&d, &app, &tree));
        let app_path = std::fs::canonicalize(&app).unwrap();
        let doc = serde_json::json!({"version": 2, "rejected": [],
            "folders": [{"path": app_path, "files": [".maki/mcp.toml"]}]});
        std::fs::write(d.join("trusted-folders.json"), doc.to_string()).unwrap();
        std::fs::write(tree.join(".maki/mcp.toml"), "").unwrap();
        assert!(trusts(&d, &app, &tree) && !trusts(&d, &tree, &tree));
        std::fs::write(tree.join(".maki/init.lua"), "").unwrap();
        assert!(!trusts(&d, &app, &tree));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn sessions_are_listed_with_their_title_and_turn() {
        let state = std::env::temp_dir().join(format!("ov-maki-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&state);
        let d = root(&state);
        std::fs::create_dir_all(d.join("usage")).unwrap();
        let p = d.join("8YmYUAC5.jsonl");
        let mut text = String::new();
        let mut look = |lines: &[&str]| {
            for l in lines {
                text.push_str(l);
                text.push('\n');
            }
            std::fs::write(&p, &text).unwrap();
            let all = sessions(&state);
            assert_eq!(all.len(), 1);
            all[0].clone()
        };
        let s = look(&[
            r#"{"t":"header","v":3,"id":"8YmYUAC5","model":"a/b","cwd":"/w","created_at":100}"#,
            r#"{"t":"msg","d":{"role":"user","content":[{"type":"text","text":"Fix it"}],"created_at":101000}}"#,
        ]);
        assert_eq!(
            (s.started_ms, s.cwd.as_deref()),
            (Some(100_000), Some("/w"))
        );
        assert_eq!(s.title.as_deref(), Some("Fix it"));
        assert!(s.turn.unwrap().running);
        let s = look(&[
            r#"{"t":"msg","d":{"role":"assistant","content":[{"type":"text","text":"Done"}],"created_at":102000}}"#,
            r#"{"t":"msg","d":{"role":"user","kind":"observation","content":[],"created_at":103000}}"#,
            r#"{"t":"meta","title":"Named","updated_at":103}"#,
        ]);
        assert_eq!(s.title.as_deref(), Some("Named"));
        assert_eq!(
            s.turn,
            Some(Turn {
                running: false,
                at_ms: 102_000
            })
        );
        assert_eq!(find(&state, "8YmYUAC5"), Some(p.clone()));
        assert_eq!(find(&state, "../8YmYUAC5"), None);
        std::fs::write(ledger(&p), "").unwrap();
        assert_eq!(ledgers(&state), [ledger(&p)]);
        std::fs::remove_dir_all(&state).unwrap();
        assert!(sessions(&state).is_empty() && ledgers(&state).is_empty());
    }
}
