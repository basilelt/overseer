use crate::follow::{millis, Digest, Follow};
use crate::scanner::unreadable;
use crate::util::parse_rfc3339;
use serde_json::Value;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// `--no-approve` leaves out the extensions of the project: they are code that Pi would run.
pub const READ_ONLY: &[&str] = &["--tools", "read,grep,find,ls", "--no-mcp", "--no-approve"];

/// The flags Pi itself repeats to resume a session, with the model and the thinking level.
const KEPT_ALONE: &[&str] = &[
    "--no-tools",
    "-nt",
    "--no-builtin-tools",
    "-nbt",
    "--no-extensions",
    "-ne",
    "--no-mcp",
    "--no-skills",
    "-ns",
    "--no-prompt-templates",
    "-np",
    "--no-themes",
    "--no-context-files",
    "-nc",
    "--approve",
    "-a",
    "--no-approve",
    "-na",
];

const KEPT_WITH_VALUE: &[&str] = &[
    "--tools",
    "-t",
    "--exclude-tools",
    "-xt",
    "--extension",
    "-e",
    "--skill",
    "--prompt-template",
    "--theme",
    "--system-prompt",
    "--append-system-prompt",
    "--models",
    "--provider",
    "--model",
    "--thinking",
    "--session-dir",
    "--agent-dir",
];

const OTHER_WITH_VALUE: &[&str] = &[
    "--api-key",
    "--mode",
    "--name",
    "-n",
    "--session",
    "--session-id",
    "--fork",
    "--use-theme",
    "--tui-mode",
    "--export",
];

pub fn home() -> PathBuf {
    crate::agents::config_dir(crate::agents::PI)
}

/// The options to start a session again with, without a prompt, a key or the session itself.
pub fn launch_flags(args: &[String]) -> Vec<String> {
    crate::procs::kept_options(args, KEPT_ALONE, KEPT_WITH_VALUE, OTHER_WITH_VALUE)
}

pub fn read_only(args: &[String]) -> bool {
    let given = crate::procs::options(args, &[KEPT_WITH_VALUE, OTHER_WITH_VALUE]);
    let reads = |t: &str| ["read", "grep", "find", "ls"].contains(&t.trim());
    let tools = given.iter().rfind(|o| ["--tools", "-t"].contains(&o.0));
    // Pi does not know `--tools=...`.
    let spaced = !args
        .iter()
        .any(|a| a.starts_with("--tools=") || a.starts_with("-t="));
    spaced
        && given.contains(&("--no-mcp", None))
        && tools.is_some_and(|t| t.1.is_some_and(|t| t.split(',').all(reads)))
}

// Pi replaces its whole command line with its name: nothing else of it can be read.
pub fn is_session(argv: &[String]) -> bool {
    crate::bind::command(argv).first().is_some_and(|a| {
        let bin = a.rsplit(['/', '\\']).next().unwrap_or(a);
        bin.trim_end_matches(".exe") == "pi"
            || a.replace('\\', "/")
                .contains("/@earendil-works/pi-coding-agent/")
    })
}

// Same rule as Pi: the decision on the closest folder wins.
pub fn trusts(home: &Path, dir: &Path) -> bool {
    let known: Value = std::fs::read(home.join("trust.json"))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    let dir = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.into());
    dir.ancestors()
        .find_map(|d| known.get(d.to_string_lossy().as_ref())?.as_bool())
        .unwrap_or(false)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Turn {
    pub running: bool,
    pub at_ms: i64,
}

#[derive(Clone, Debug)]
pub struct Session {
    pub id: String,
    pub cwd: Option<String>,
    pub started_ms: Option<i64>,
    pub activity_ms: i64,
    pub path: PathBuf,
    pub title: Option<String>,
    pub turn: Option<Turn>,
}

#[derive(Clone, Default)]
struct Kept {
    id: Option<String>,
    cwd: Option<String>,
    started_ms: Option<i64>,
    first: Option<String>,
    name: Option<String>,
    turn: Option<Turn>,
}

fn has(line: &[u8], needle: &str) -> bool {
    std::str::from_utf8(line).is_ok_and(|s| s.contains(needle))
}

impl Digest for Kept {
    fn begun(&self) -> bool {
        self.first.is_some()
    }

    fn line(&mut self, line: &[u8]) {
        let head = self.id.is_none() && has(line, "\"session\"");
        let message = has(line, "\"message\"");
        if !(head || message || has(line, "\"session_info\"")) {
            return;
        }
        let Ok(v) = serde_json::from_slice::<Value>(line) else {
            return;
        };
        let at = v["timestamp"].as_str().and_then(parse_rfc3339);
        match v["type"].as_str() {
            Some("session") => {
                self.id = v["id"].as_str().map(str::to_string);
                self.cwd = v["cwd"].as_str().map(str::to_string);
                self.started_ms = at;
            }
            Some("session_info") => {
                let name = v["name"].as_str().map(str::trim).filter(|n| !n.is_empty());
                self.name = name.map(str::to_string);
            }
            Some("message") => {
                let m = &v["message"];
                let running = match m["role"].as_str() {
                    Some("user") => {
                        if self.first.is_none() {
                            let (text, _) = crate::chat::said(&m["content"], true);
                            self.first = crate::naming::clean_typed(&text);
                        }
                        true
                    }
                    Some("toolResult") => true,
                    Some("assistant") => m["stopReason"] == "toolUse",
                    _ => return,
                };
                self.turn = Some(Turn {
                    running,
                    at_ms: at.unwrap_or(0),
                });
            }
            _ => {}
        }
    }
}

static FILES: Follow<Kept> = Follow::new();
static SETTING: Mutex<Option<(PathBuf, i64, Option<PathBuf>)>> = Mutex::new(None);

fn setting(home: &Path) -> Option<PathBuf> {
    let file = home.join("settings.json");
    let mtime = std::fs::metadata(&file).map_or(0, |m| millis(&m));
    let mut g = SETTING.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, _, dir)) = g.as_ref().filter(|s| s.0 == file && s.1 == mtime) {
        return dir.clone();
    }
    let v: Value = std::fs::read(&file)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    let dir = v["sessionDir"].as_str().filter(|d| !d.is_empty());
    let dir = dir.map(crate::expand).filter(|d| d.is_absolute());
    *g = Some((file, mtime, dir.clone()));
    dir
}

/// Where Pi writes its sessions: a folder per project, or the one the user chose, without subfolders.
pub fn root(home: &Path) -> PathBuf {
    let var = std::env::var_os("PI_CODING_AGENT_SESSION_DIR").filter(|v| !v.is_empty());
    var.map(PathBuf::from)
        .filter(|_| home == self::home())
        .or_else(|| setting(home))
        .unwrap_or_else(|| home.join("sessions"))
}

fn files(root: &Path) -> Vec<PathBuf> {
    let list = |dir: &Path| -> Vec<std::fs::DirEntry> {
        std::fs::read_dir(dir)
            .map_err(|e| unreadable(crate::agents::PI, &e))
            .map(|rd| rd.flatten().collect())
            .unwrap_or_default()
    };
    let session = |p: &Path| p.extension().is_some_and(|x| x == "jsonl");
    let mut out = vec![];
    for e in list(root) {
        let p = e.path();
        if e.file_type().is_ok_and(|t| t.is_dir()) {
            out.extend(list(&p).iter().map(|e| e.path()).filter(|p| session(p)));
        } else if session(&p) {
            out.push(p);
        }
    }
    out
}

pub fn sessions(home: &Path) -> Vec<Session> {
    let root = root(home);
    let files = files(&root);
    let mut out: std::collections::HashMap<String, Session> = Default::default();
    for path in &files {
        let m = match std::fs::metadata(path) {
            Ok(m) if m.is_file() => m,
            Ok(_) => continue,
            Err(e) => {
                unreadable(crate::agents::PI, &e);
                continue;
            }
        };
        let mtime = millis(&m);
        let Some(k) = FILES.read(path, &m, mtime) else {
            continue;
        };
        let Some(id) = k.id.filter(|i| crate::util::safe_session_id(i)) else {
            continue;
        };
        if out.get(&id).is_some_and(|o| o.activity_ms >= mtime) {
            continue;
        }
        let s = Session {
            id: id.clone(),
            cwd: k.cwd.filter(|c| !c.is_empty()),
            started_ms: k.started_ms,
            activity_ms: mtime,
            path: path.clone(),
            title: k.name.or(k.first),
            turn: k.turn,
        };
        out.insert(id, s);
    }
    let seen: HashSet<&Path> = files.iter().map(PathBuf::as_path).collect();
    FILES.retain(&root, |p| seen.contains(p));
    out.into_values().collect()
}

pub fn find(home: &Path, id: &str) -> Option<PathBuf> {
    let end = format!("_{id}.jsonl");
    let named = |p: &PathBuf| p.to_string_lossy().ends_with(&end);
    let newest = |p: &PathBuf| std::fs::metadata(p).map_or(0, |m| millis(&m));
    files(&root(home))
        .into_iter()
        .filter(|p| named(p) && p.is_file())
        .max_by_key(newest)
}

/// The entries of the branch the session is on: Pi keeps the ones the user went back from.
pub struct Branch {
    parents: std::collections::HashMap<String, Option<String>>,
    leaf: Option<String>,
}

impl Branch {
    pub fn of(path: &Path) -> Option<Branch> {
        use std::io::BufRead;
        #[derive(serde::Deserialize)]
        struct Link {
            id: String,
            #[serde(rename = "parentId")]
            parent: Option<String>,
            #[serde(rename = "type")]
            kind: String,
        }
        let mut b = Branch {
            parents: Default::default(),
            leaf: None,
        };
        let mut r = std::io::BufReader::new(std::fs::File::open(path).ok()?);
        let mut line = vec![];
        while r.read_until(b'\n', &mut line).ok()? > 0 {
            if let Ok(l) = serde_json::from_slice::<Link>(&line) {
                if l.kind != "session" {
                    b.leaf = Some(l.id.clone());
                    b.parents.insert(l.id, l.parent);
                }
            }
            line.clear();
        }
        Some(b)
    }

    pub fn ids(self) -> HashSet<String> {
        let mut out = HashSet::new();
        let mut at = self.leaf;
        while let Some(id) = at {
            at = self.parents.get(&id).cloned().flatten();
            if !out.insert(id) {
                break;
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> Vec<String> {
        s.split_whitespace().map(str::to_string).collect()
    }

    fn dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ov-pi-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn a_session_starts_again_with_its_limits_but_without_its_prompt_or_a_key() {
        for (args, want) in [
            (
                "--tools read,ls --no-mcp fix it",
                "--tools read,ls --no-mcp",
            ),
            (
                "--api-key k --model a/b --thinking high x",
                "--model a/b --thinking high",
            ),
            ("--provider p --model m x", "--provider p --model m"),
            (
                "--session-id s --name n -xt bash -- --tools bash",
                "-xt bash",
            ),
            ("-c -nc @notes.md", "-nc"),
            ("--session s -a", "-a"),
            ("--tools", ""),
        ] {
            assert_eq!(launch_flags(&v(args)), v(want), "{args}");
        }
    }

    #[test]
    fn only_reading_tools_without_mcp_are_read_only() {
        for (args, want) in [
            ("--tools read,grep,find,ls --no-mcp", true),
            ("--tools read --no-mcp --model x", true),
            ("--tools read", false),
            ("--no-mcp", false),
            ("--tools read,bash --no-mcp", false),
            ("--tools read --no-mcp --tools bash", false),
            ("--tools bash -- --tools read --no-mcp", false),
            ("--append-system-prompt --tools read --no-mcp", false),
            ("--append-system-prompt x --tools read --no-mcp", true),
            ("--tools read --append-system-prompt --no-mcp", false),
            ("--tools=read --no-mcp", false),
            ("--no-mcp --tools", false),
            ("", false),
        ] {
            assert_eq!(read_only(&v(args)), want, "{args}");
        }
        assert!(read_only(&v(&READ_ONLY.join(" "))));
    }

    #[test]
    fn the_process_is_known_by_its_name_or_its_script() {
        for (argv, want) in [
            ("pi", true),
            ("/usr/local/bin/pi --model x", true),
            ("node /usr/bin/pi", true),
            (
                "node /x/node_modules/@earendil-works/pi-coding-agent/dist/cli.js",
                true,
            ),
            (
                r"node.exe C:\x\@earendil-works\pi-coding-agent\dist\cli.js",
                true,
            ),
            ("vim pi", false),
            ("sh /usr/local/bin/pi", true),
            ("node server.js pi", false),
            ("python3 /home/me/pi", false),
            ("pip", false),
        ] {
            assert_eq!(is_session(&v(argv)), want, "{argv}");
        }
        assert!(!is_session(&[]));
    }

    const HEAD: &str = r#"{"type":"session","version":3,"id":"s1","timestamp":"2026-12-31T10:00:00.000Z","cwd":"/w/app"}"#;

    #[test]
    fn sessions_are_listed_with_their_name_and_turn() {
        let home = dir("list");
        let d = home.join("sessions/--w-app--");
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join("2026-12-31T10-00-00-000Z_s1.jsonl");
        let user = r#"{"type":"message","id":"a","parentId":null,"timestamp":"2026-12-31T10:00:01.000Z","message":{"role":"user","content":[{"type":"text","text":"Fix the login"}]}}"#;
        let call = r#"{"type":"message","id":"b","parentId":"a","timestamp":"2026-12-31T10:00:02.000Z","message":{"role":"assistant","content":[],"stopReason":"toolUse"}}"#;
        let stop = r#"{"type":"message","id":"c","parentId":"b","timestamp":"2026-12-31T10:00:03.000Z","message":{"role":"assistant","content":[],"stopReason":"stop"}}"#;
        let named = r#"{"type":"session_info","id":"d","parentId":"c","timestamp":"2026-12-31T10:00:04.000Z","name":"Login work"}"#;
        let mut text = String::new();
        let mut look = |lines: &[&str]| {
            for l in lines {
                text.push_str(l);
                text.push('\n');
            }
            std::fs::write(&p, &text).unwrap();
            sessions(&home).pop().unwrap()
        };
        let s = look(&[HEAD, user]);
        assert_eq!((s.id.as_str(), s.cwd.as_deref()), ("s1", Some("/w/app")));
        assert_eq!(s.title.as_deref(), Some("Fix the login"));
        assert!(s.turn.unwrap().running && s.started_ms.is_some());
        assert!(look(&[call]).turn.unwrap().running);
        assert!(!look(&[stop]).turn.unwrap().running);
        assert_eq!(look(&[named]).title.as_deref(), Some("Login work"));
        assert_eq!(find(&home, "s1"), Some(p.clone()));
        assert_eq!(find(&home, "1"), None);
        std::fs::write(d.join("notes.jsonl"), "{}\n").unwrap();
        assert_eq!(sessions(&home).len(), 1);
        std::fs::remove_dir_all(&home).unwrap();
        assert!(sessions(&home).is_empty());
    }

    #[test]
    fn a_session_that_begins_with_a_screenshot_has_its_first_words_as_title() {
        let home = dir("screenshot");
        let d = home.join("sessions/--w-app--");
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join("x_s1.jsonl");
        let user = |id: &str, text: &str, image: usize| {
            serde_json::json!({"type": "message", "id": id, "parentId": null,
                "timestamp": "2026-12-31T10:00:01.000Z",
                "message": {"role": "user", "content": [
                    {"type": "image", "mimeType": "image/png", "data": "A".repeat(image)},
                    {"type": "text", "text": text}]}})
        };
        let first = user("a", "Fix the header", 3 << 20);
        let then = user("b", "ok thanks", 0);
        std::fs::write(&p, format!("{HEAD}\n{first}\n{then}\n")).unwrap();
        let s = sessions(&home).pop().unwrap();
        assert_eq!(s.title.as_deref(), Some("Fix the header"));
        std::fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn sessions_are_read_from_the_folder_the_user_chose() {
        let home = dir("chosen");
        let mine = home.join("mine");
        std::fs::create_dir_all(&mine).unwrap();
        let set = serde_json::json!({ "sessionDir": mine });
        std::fs::write(home.join("settings.json"), set.to_string()).unwrap();
        std::fs::write(mine.join("x_s1.jsonl"), format!("{HEAD}\n")).unwrap();
        assert_eq!(sessions(&home).len(), 1);
        std::fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn the_closest_trust_decision_wins() {
        let d = std::fs::canonicalize(dir("trust")).unwrap();
        let (yes, no) = (d.join("yes"), d.join("yes/no"));
        std::fs::create_dir_all(&no).unwrap();
        assert!(!trusts(&d, &yes));
        let t = serde_json::json!({ yes.to_string_lossy(): true, no.to_string_lossy(): false });
        std::fs::write(d.join("trust.json"), t.to_string()).unwrap();
        assert!(trusts(&d, &yes) && !trusts(&d, &no) && !trusts(&d, &d));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_branch_leaves_out_what_the_user_went_back_from() {
        let d = dir("branch");
        let p = d.join("s.jsonl");
        let link = |id: &str, parent: &str| match parent {
            "" => format!("{{\"type\":\"message\",\"id\":\"{id}\",\"parentId\":null}}\n"),
            p => format!("{{\"type\":\"message\",\"id\":\"{id}\",\"parentId\":\"{p}\"}}\n"),
        };
        let text = [("a", ""), ("b", "a"), ("c", "b"), ("d", "a"), ("e", "d")]
            .map(|(id, parent)| link(id, parent))
            .concat();
        std::fs::write(&p, format!("{HEAD}\n{text}")).unwrap();
        let mut ids: Vec<String> = Branch::of(&p).unwrap().ids().into_iter().collect();
        ids.sort();
        assert_eq!(ids, ["a", "d", "e"]);
        std::fs::remove_dir_all(&d).unwrap();
    }
}
