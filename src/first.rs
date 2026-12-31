use crate::deliver::StartupPrompt;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

const FILE: &str = "prompts.json";

/// The text a terminal's agent gets once it is ready, kept on disk until the agent has it: the
/// dialog it waits behind can outlive this daemon.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct First {
    pub text: String,
    pub startup: StartupPrompt,
    /// Ids of the task messages that are part of the text.
    pub messages: Vec<String>,
    /// Since when it waits: the same words said before do not count.
    pub at_ms: i64,
}

#[derive(Default)]
struct Store {
    map: HashMap<String, First>,
    dir: Option<PathBuf>,
}

static STORE: Mutex<Option<Store>> = Mutex::new(None);

fn store<T>(f: impl FnOnce(&mut Store) -> T) -> T {
    f(STORE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get_or_insert_with(Store::default))
}

impl Store {
    fn save(&self) {
        let Some(dir) = &self.dir else {
            return;
        };
        let path = dir.join(FILE);
        let r = match self.map.is_empty() {
            true => match std::fs::remove_file(&path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
                _ => Ok(()),
            },
            false => serde_json::to_string(&self.map)
                .map_err(|e| e.to_string())
                .and_then(|s| crate::install::atomic_write(&path, &s)),
        };
        if let Err(e) = r {
            crate::dlog::line("warn", &format!("{}: {e}", path.display()));
        }
    }
}

pub fn load(dir: &Path) {
    let map = std::fs::read(dir.join(FILE))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    store(|s| {
        *s = Store {
            map,
            dir: Some(dir.into()),
        }
    });
}

pub fn dir() -> Option<PathBuf> {
    store(|s| s.dir.clone())
}

pub fn put(term: &str, mut f: First) {
    if f.at_ms == 0 {
        f.at_ms = crate::util::now_ms();
    }
    store(|s| {
        s.map.insert(term.into(), f);
        s.save();
    });
}

pub fn get(term: &str) -> Option<First> {
    store(|s| s.map.get(term).cloned())
}

pub fn terms() -> Vec<String> {
    store(|s| s.map.keys().cloned().collect())
}

pub fn forget(term: &str) {
    store(|s| {
        if s.map.remove(term).is_some() {
            s.save();
        }
    });
}

const HEAD: u64 = 16 << 20;

/// Whether the user said this text in a session's transcript. The folder and the branch written
/// there are named after the task, so only what the user said counts. A first prompt is near the
/// start, and any later text near the end.
pub fn said(transcript: &Path, text: &str, since_ms: i64, lately: bool) -> bool {
    use crate::pasted::squash;
    use std::io::{Read, Seek, SeekFrom};
    let file = match transcript.is_dir() {
        true => transcript.join("messages.jsonl"),
        false => transcript.to_path_buf(),
    };
    let mut raw = vec![];
    let read = std::fs::File::open(file).and_then(|mut f| {
        let len = f.metadata()?.len();
        if lately && len > HEAD {
            f.seek(SeekFrom::Start(len - HEAD))?;
        }
        f.take(HEAD).read_to_end(&mut raw)
    });
    if read.is_err() {
        return false;
    }
    // Claude writes a command there as its name and what follows it.
    fn command(said: &str) -> Option<String> {
        let part = |tag: &str| {
            let (_, rest) = said.split_once(&format!("<{tag}>"))?;
            Some(rest.split_once(&format!("</{tag}>"))?.0)
        };
        let args = part("command-args").unwrap_or_default();
        Some(format!("{} {args}", part("command-name")?))
    }
    fn is(said: &str, text: &str) -> bool {
        let want = &squash(text);
        if said.trim_start().starts_with('<') && !text.trim_start().starts_with('<') {
            return text.starts_with('/') && command(said).is_some_and(|c| squash(&c) == *want);
        }
        let text = squash(said);
        text == *want
            || (want.chars().count() >= 12
                && (text.starts_with(want.as_str()) || text.ends_with(want.as_str())))
    }
    fn holds(v: &Value, want: &str, since_ms: i64, user: bool) -> bool {
        match v {
            Value::String(s) => {
                let all = (usize::MAX, usize::MAX);
                user && (is(s, want) || is(&crate::chat::unwrap_pastes(s, all).0, want))
            }
            Value::Array(a) => a.iter().any(|v| holds(v, want, since_ms, user)),
            Value::Object(o) => {
                let kind = |k: &str| o.get(k).and_then(Value::as_str);
                let at = kind("timestamp").and_then(crate::util::parse_rfc3339);
                if at.is_some_and(|at| at + 1000 < since_ms) {
                    return false;
                }
                if let Some(typed) = crate::chat::queued_prompt(v) {
                    return holds(typed, want, since_ms, true);
                }
                let user = match kind("role").or(kind("type")) {
                    Some("user") => true,
                    Some("text" | "input_text" | "message") => user,
                    Some(_) => false,
                    None => user,
                };
                o.iter().any(|(k, v)| match v {
                    Value::String(_) => {
                        matches!(&k[..], "text" | "content" | "message")
                            && holds(v, want, since_ms, user)
                    }
                    _ => holds(v, want, since_ms, user),
                })
            }
            _ => false,
        }
    }
    let raw = String::from_utf8_lossy(&raw);
    let codex = |v: &Value| {
        let at = v["timestamp"].as_str().and_then(crate::util::parse_rfc3339);
        at.is_none_or(|at| at + 1000 >= since_ms)
            && crate::chat::codex_prompt(&v["payload"]).is_some_and(|(said, _)| is(&said, text))
    };
    let json = |s: &str| {
        let v = serde_json::from_str(s);
        v.is_ok_and(|v| holds(&v, text, since_ms, false) || codex(&v))
    };
    raw.lines().any(json) || json(&raw)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said(f: &Path, text: &str, since_ms: i64) -> bool {
        super::said(f, text, since_ms, false)
    }

    #[test]
    fn a_text_is_found_in_what_the_user_said_whatever_the_layout() {
        use serde_json::json;
        let dir = std::env::temp_dir().join(format!("sb-said-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let text = "Fix the login\n\nLe bouton \"été\" ne marche pas.";
        let f = dir.join("messages.jsonl");
        assert!(!said(&f, text, 0));
        std::fs::write(&f, "{\"type\":\"system\"}\nnot json\n").unwrap();
        assert!(!said(&f, text, 0) && !said(&f, "/review", 0));
        let typed = format!("{text}\n");
        for line in [
            json!({"type": "user", "cwd": "/w", "message": {"role": "user", "content": typed}}),
            json!({"type": "user", "message": {"role": "user", "content": [{"type": "text", "text": typed}]}}),
            json!({"type": "response_item", "payload": {"type": "message", "role": "user", "content": [{"type": "input_text", "text": typed}]}}),
            json!({"messages": [{"type": "user", "content": [{"text": typed}]}]}),
            json!({"type": "event_msg", "payload": {"type": "user_message", "message": typed}}),
            json!({"type": "event_msg", "payload": {"type": "item_completed", "item": {"type": "UserMessage", "content": [{"type": "text", "text": typed}]}}}),
            json!({"role": "user", "content": typed}),
        ] {
            std::fs::write(&f, format!("{{}}\n{line}\n")).unwrap();
            assert!(said(&f, text, 0) && said(&dir, text, 0), "{line}");
            assert!(
                !said(&f, "Fix the logout", 0) && !said(&f, "bouton", 0),
                "{line}"
            );
            std::fs::write(&f, serde_json::to_string_pretty(&line).unwrap()).unwrap();
            assert!(said(&f, text, 0), "{line}");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_text_in_paste_tags_or_queued_while_the_agent_works_is_found() {
        use serde_json::json;
        let f = std::env::temp_dir().join(format!("sb-said-tags-{}", std::process::id()));
        let text = "Fix the login\n\nThe button does nothing when clicked twice.";
        let tagged =
            |s: &str| format!("<pasted_content id=\"7a\">\n{s}\n</pasted_content id=\"7a\">\n");
        let user = |c: Value| json!({"type": "user", "message": {"role": "user", "content": c}});
        let queued = |mode: &str, c: Value| {
            json!({"type": "attachment", "timestamp": "2026-10-29T10:00:00Z",
                "attachment": {"type": "queued_command", "commandMode": mode, "prompt": c}})
        };
        let part = |s: &str| json!([{"type": "text", "text": s}]);
        let quoting = format!("Why does this show its tags?\n{}", tagged("x"));
        let outer = tagged("@").replace("7a", "8b").replace('@', &quoting);
        let long = format!("{text}\n{}", "one more line\n".repeat(400));
        let at = crate::util::parse_rfc3339("2026-10-29T10:00:00Z").unwrap();
        for (line, text) in [
            (user(json!(tagged(text))), text),
            (user(json!(tagged(&long))), &long),
            (user(part(&tagged(text))), text),
            (queued("prompt", json!(text)), text),
            (queued("prompt", json!(tagged(text))), text),
            (queued("prompt", part(text)), text),
            (user(json!(quoting)), &quoting),
            (user(json!(outer)), &quoting),
        ] {
            std::fs::write(&f, line.to_string()).unwrap();
            assert!(said(&f, text, at), "{line}");
            assert!(!said(&f, "Fix the logout", at), "{line}");
        }
        assert!(!said(&f, text, at + 60_000), "said before it was asked for");
        let task = queued("task-notification", json!(text));
        std::fs::write(&f, task.to_string()).unwrap();
        assert!(!said(&f, text, 0));
        std::fs::remove_file(f).unwrap();
    }

    #[test]
    fn a_text_that_starts_like_a_command_or_a_tag_counts_only_once_it_is_there() {
        use serde_json::json;
        let f = std::env::temp_dir().join(format!("sb-said-cmd-{}", std::process::id()));
        let write = |s: &str| {
            let v = json!({"type": "user", "message": {"role": "user", "content": s}});
            std::fs::write(&f, v.to_string()).unwrap();
        };
        write("hello");
        assert!(!said(&f, "/settings page crashes on load", 0));
        assert!(!said(&f, "<Button> does nothing", 0));
        write("/settings page crashes on load");
        assert!(said(&f, "/settings page crashes on load", 0));
        write("<Button> does nothing");
        assert!(said(&f, "<Button> does nothing", 0));
        write("<command-message>review</command-message>\n<command-name>/review</command-name>\n<command-args>the login</command-args>");
        assert!(said(&f, "/review the login", 0));
        assert!(!said(&f, "/review", 0) && !said(&f, "review the login", 0));
        write("<command-name>/review</command-name>");
        assert!(said(&f, "/review", 0));
        std::fs::remove_file(f).unwrap();
    }

    #[test]
    fn a_later_text_is_searched_near_the_end_of_a_long_transcript() {
        use serde_json::json;
        use std::io::Write;
        let f = std::env::temp_dir().join(format!("sb-said-long-{}", std::process::id()));
        let user = |s: &str| json!({"type": "user", "message": {"role": "user", "content": s}});
        let mut w = std::fs::File::create(&f).unwrap();
        writeln!(w, "{}", user("the first words")).unwrap();
        let filler = format!("{{\"x\":\"{}\"}}\n", "y".repeat(1 << 20));
        for _ in 0..17 {
            w.write_all(filler.as_bytes()).unwrap();
        }
        writeln!(w, "{}", user("the last words")).unwrap();
        for (lately, there, gone) in [
            (false, "the first words", "the last words"),
            (true, "the last words", "the first words"),
        ] {
            assert!(super::said(&f, there, 0, lately) && !super::said(&f, gone, 0, lately));
        }
        std::fs::remove_file(f).unwrap();
    }

    #[test]
    fn a_folder_or_an_answer_named_like_the_prompt_is_not_the_prompt() {
        use serde_json::json;
        let f = std::env::temp_dir().join(format!("sb-said-dir-{}", std::process::id()));
        let wt = "/w/task-1-fix-the-login";
        let note = format!("# AGENTS.md instructions for {wt}\n\nRun the tests.");
        let lines = [
            json!({"type": "user", "cwd": wt, "gitBranch": "task/1-fix-the-login", "message": {"role": "user", "content": "hello"}}),
            json!({"type": "session_meta", "payload": {"cwd": wt}}),
            json!({"payload": {"type": "message", "role": "user", "content": [{"type": "input_text", "text": format!("<environment_context>{wt}</environment_context>")}, {"type": "input_text", "text": note}]}}),
            json!({"type": "assistant", "message": {"role": "assistant", "content": [{"type": "text", "text": "Fix the login"}]}}),
            json!({"type": "user", "message": {"role": "user", "content": [{"type": "tool_result", "content": "Fix the login"}]}}),
        ];
        let all: Vec<String> = lines.iter().map(|l| l.to_string()).collect();
        std::fs::write(&f, all.join("\n")).unwrap();
        assert!(!said(&f, "fix the login", 0));
        assert!(!said(&f, "tests", 0));
        assert!(said(&f, "hello!", 0));
        let old = json!({"timestamp": "2026-10-29T10:00:00Z", "message": {"role": "user", "content": "carry on"}});
        std::fs::write(&f, old.to_string()).unwrap();
        let at = crate::util::parse_rfc3339("2026-10-29T10:00:00Z").unwrap();
        assert!(said(&f, "carry on", at) && said(&f, "carry on", at + 900));
        assert!(
            !said(&f, "carry on", at + 60_000),
            "said before it was asked for"
        );
        std::fs::remove_file(f).unwrap();
    }

    #[test]
    fn a_prompt_is_read_back_until_it_is_forgotten() {
        let dir = std::env::temp_dir().join(format!("sb-first-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let read = || -> HashMap<String, First> {
            std::fs::read(dir.join(FILE))
                .map(|b| serde_json::from_slice(&b).unwrap())
                .unwrap_or_default()
        };
        let f = First {
            text: "Fix the login".into(),
            startup: StartupPrompt::AnswerForUser,
            messages: vec!["m1".into()],
            at_ms: 5,
        };
        let mut s = Store {
            dir: Some(dir.clone()),
            ..Default::default()
        };
        s.map.insert("t1".into(), f.clone());
        s.save();
        assert_eq!(read(), HashMap::from([("t1".to_string(), f)]));
        s.map.clear();
        s.save();
        assert!(!dir.join(FILE).exists());
        s.save();
        std::fs::remove_dir_all(dir).unwrap();
    }
}
