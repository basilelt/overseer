use crate::procs::Probe;
use crate::registry::{HookState, Registry};
use crate::sys::OpenOptionsExt;
use crate::util::now_ms;
use serde_json::{json, Value};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;

pub const CLAUDE_EVENTS: &[&str] = &[
    "SessionStart",
    "UserPromptSubmit",
    "Stop",
    "StopFailure",
    "Notification",
    "PermissionRequest",
    "Elicitation",
    "PostToolUse",
    "PostToolUseFailure",
    "SubagentStart",
    "SubagentStop",
    "TaskCreated",
    "TaskCompleted",
    "SessionEnd",
];

pub const CODEX_EVENTS: &[&str] = &[
    "SessionStart",
    "UserPromptSubmit",
    "Stop",
    "PermissionRequest",
    "PostToolUse",
    "SubagentStart",
    "SubagentStop",
    "SessionEnd",
];

pub const GEMINI_EVENTS: &[&str] = &[
    "SessionStart",
    "BeforeAgent",
    "AfterAgent",
    "Notification",
    "SessionEnd",
];

pub const COPILOT_EVENTS: &[&str] = &[
    "sessionStart",
    "userPromptSubmitted",
    "agentStop",
    "notification",
    "sessionEnd",
];

pub const VIBE_EVENTS: &[&str] = &[
    "session_start",
    "pre_agent",
    "post_agent",
    "post_tool",
    "notification",
    "session_end",
];

pub const VIBE_MAIN_ONLY: &[&str] = &["pre_agent", "post_agent"];

pub const CURSOR_EVENTS: &[&str] = &["sessionStart", "beforeSubmitPrompt", "stop", "sessionEnd"];

const MAX_STDIN: u64 = 1 << 20;

pub fn canonical<'a>(event: &'a str, notification_type: Option<&str>) -> &'a str {
    match event {
        "BeforeAgent" | "userPromptSubmitted" | "beforeSubmitPrompt" | "pre_agent" => {
            "UserPromptSubmit"
        }
        "AfterAgent" | "agentStop" | "stop" | "post_agent" => "Stop",
        "sessionStart" | "session_start" => "SessionStart",
        "sessionEnd" | "session_end" => "SessionEnd",
        "post_tool" => "PostToolUse",
        "errorOccurred" => "StopFailure",
        "notification" | "Notification" => match notification_type {
            Some("agent_idle" | "agent_completed" | "turn_completed") => "Stop",
            Some("turn_failed") => "StopFailure",
            Some("approval_requested") => "PermissionRequest",
            Some("question_asked") => "Elicitation",
            _ => "Notification",
        },
        e => e,
    }
}

pub fn spool_record(
    agent: &str,
    event: &str,
    stdin: &[u8],
    pid: Option<u32>,
    env: impl Fn(&str) -> Option<String>,
    at_ms: i64,
) -> Value {
    let v: Value = serde_json::from_slice(stdin).unwrap_or(Value::Null);
    let s = |k: &str| v[k].as_str().filter(|s| !s.is_empty());
    let raw = s("hook_event_name").unwrap_or(event);
    let event = canonical(raw, s("notification_type"));
    let mut rec = json!({ "agent": agent, "event": event, "at": at_ms });
    for (key, val) in [
        ("sessionId", s("session_id").map(str::to_string)),
        ("cwd", s("cwd").map(str::to_string)),
        (
            "notificationType",
            s("notification_type").map(str::to_string),
        ),
        ("tmuxPane", env("TMUX_PANE")),
        ("termId", env("OVERSEER_TERM_ID")),
    ] {
        if let Some(val) = val {
            rec[key] = json!(val);
        }
    }
    if let Some(p) = pid {
        rec["pid"] = json!(p);
    }
    if let Some(argv) = v["argv"].as_array().filter(|_| agent == crate::agents::PI) {
        let argv: Vec<String> = argv
            .iter()
            .filter_map(|a| a.as_str().map(str::to_string))
            .collect();
        rec["args"] = json!(crate::pi::launch_flags(&argv));
    }
    if v["behind"] == true && agent == crate::agents::MAKI {
        rec["behind"] = json!(true);
    }
    rec
}

pub fn append_spool(state_dir: &Path, rec: &Value) -> std::io::Result<()> {
    let dir = state_dir.join("spool");
    crate::mkdir_private(&dir)?;
    let name = match rec["pid"].as_u64() {
        Some(p) => format!("{p}.jsonl"),
        None => "nopid.jsonl".into(),
    };
    let mut line = serde_json::to_vec(rec)?;
    line.push(b'\n');
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(dir.join(name))?
        .write_all(&line)
}

/// Stands for the pid of an agent that cannot tell its own.
pub const PARENT: &str = "parent";

fn parent_pid() -> Option<u32> {
    #[cfg(unix)]
    return Some(std::os::unix::process::parent_id());
    #[cfg(not(unix))]
    None
}

/// The event of a session no one can type in: a program started it.
pub const HEADLESS: &str = "Headless";

pub fn run_hook(state_dir: &Path, agent: &str, event: &str, pid_arg: Option<&str>) {
    let mut buf = vec![];
    let _ = std::io::stdin().take(MAX_STDIN).read_to_end(&mut buf);
    let pid = match pid_arg {
        Some(PARENT) => parent_pid(),
        p => p.and_then(|p| p.parse().ok()),
    };
    let rec = spool_record(agent, event, &buf, pid, |k| std::env::var(k).ok(), now_ms());
    let _ = append_spool(state_dir, &rec);
}

pub fn apply(h: &mut HookState, ev: &Value) {
    let event = ev["event"].as_str().unwrap_or("");
    h.event = event.to_string();
    h.at_ms = h.at_ms.max(ev["at"].as_i64().unwrap_or(0));
    if let Some(p) = ev["pid"].as_u64() {
        h.pid = Some(p as u32);
    }
    if ev["behind"] != true {
        h.shown_ms = h.shown_ms.max(ev["at"].as_i64());
    }
    if let Some(p) = ev["tmuxPane"].as_str() {
        h.pane = Some(p.to_string());
    }
    if let Some(a) = ev["args"].as_array() {
        let args = a.iter().filter_map(|a| a.as_str().map(str::to_string));
        h.args = Some(args.collect());
    }
    match event {
        "SessionStart" => {
            h.busy = false;
            h.needs_input = false;
            h.subagents = 0;
            h.tasks = 0;
        }
        "UserPromptSubmit" => {
            h.busy = true;
            h.needs_input = false;
        }
        "Stop" | "StopFailure" => {
            h.busy = false;
            h.needs_input = false;
        }
        // The session is gone: a lost SubagentStop must not outlive it.
        "SessionEnd" | HEADLESS => {
            h.busy = false;
            h.needs_input = false;
            h.subagents = 0;
            h.tasks = 0;
        }
        "Notification" => {
            h.needs_input = !matches!(
                ev["notificationType"].as_str(),
                Some("idle_prompt" | "auth_success")
            )
        }
        "PermissionRequest" | "Elicitation" => h.needs_input = true,
        "PostToolUse" | "PostToolUseFailure" => h.needs_input = false,
        "SubagentStart" => h.subagents += 1,
        "SubagentStop" => h.subagents = (h.subagents - 1).max(0),
        "TaskCreated" => h.tasks += 1,
        "TaskCompleted" => h.tasks = (h.tasks - 1).max(0),
        _ => {}
    }
}

pub fn session_key(agent: &str, ev: &Value) -> Option<String> {
    let term = ev["termId"].as_str().filter(|t| !t.is_empty());
    let by_session = crate::agents::get(agent).is_some_and(|a| a.sessions());
    match (ev["sessionId"].as_str(), term) {
        (Some(s), _) if by_session => Some(s.to_string()),
        (_, Some(t)) => Some(term_key(t)),
        (Some(s), None) => Some(s.to_string()),
        (None, None) => None,
    }
}

pub fn term_key(term_id: &str) -> String {
    format!("term:{term_id}")
}

const NOPID_KEEP: u64 = 64 << 10;
const ASIDE_MS: i64 = 60_000;

/// What the name of a file set aside says: how much of it was read, when, and its name before.
fn set_aside(name: &str) -> Option<(u64, i64, &str)> {
    let name = name.strip_suffix(".old")?;
    let mut parts = name.strip_prefix("aside-")?.splitn(3, '-');
    let (off, at) = (parts.next()?.parse().ok()?, parts.next()?.parse().ok()?);
    Some((off, at, parts.next()?))
}

/// Reads the new events of the spool. The caller holds a write transaction: offsets and states are
/// saved together. Hooks append without a lock, so a finished file is renamed first and removed a
/// minute later: what a hook that had it open still writes is read meanwhile. The rename cannot be
/// rolled back, so the new name says what was read before this transaction.
pub fn ingest(state_dir: &Path, reg: &Registry, probe: &dyn Probe) -> Result<usize, String> {
    ingest_at(state_dir, reg, probe, now_ms())
}

fn ingest_at(
    state_dir: &Path,
    reg: &Registry,
    probe: &dyn Probe,
    now: i64,
) -> Result<usize, String> {
    let spool = state_dir.join("spool");
    let Ok(dir) = std::fs::read_dir(&spool) else {
        return Ok(0);
    };
    let names: Vec<String> = dir
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .collect();
    let mut events: Vec<Value> = vec![];
    let mut saved = reg.spool_offsets()?;
    for name in &names {
        let Some((off, _, before)) = set_aside(name).filter(|_| !saved.contains_key(name)) else {
            continue;
        };
        if saved.remove(before).is_some() {
            reg.set_spool_offset(before, None)?;
        }
        reg.set_spool_offset(name, Some(off))?;
        saved.insert(name.clone(), off);
    }
    for name in names {
        let aside = set_aside(&name);
        if aside.is_none() && !name.ends_with(".jsonl") {
            continue;
        }
        let path = spool.join(&name);
        let known = saved.remove(&name);
        let Ok(mut f) = std::fs::File::open(&path) else {
            continue;
        };
        let Ok(len) = f.metadata().map(|m| m.len()) else {
            continue;
        };
        let off = known.filter(|o| *o <= len).unwrap_or(0);
        let mut end = off;
        if off < len {
            let mut buf = vec![];
            if f.seek(SeekFrom::Start(off)).is_err() || f.read_to_end(&mut buf).is_err() {
                continue;
            }
            let complete = buf.iter().rposition(|b| *b == b'\n').map_or(0, |i| i + 1);
            events.extend(
                buf[..complete]
                    .split(|b| *b == b'\n')
                    .filter_map(|l| serde_json::from_slice::<Value>(l).ok()),
            );
            end += complete as u64;
        }
        let over = match (aside, name.trim_end_matches(".jsonl").parse::<u32>()) {
            (Some((_, at, _)), _) => end == off && (now - at).abs() >= ASIDE_MS,
            (None, Ok(pid)) => probe.info(pid).is_none(),
            (None, Err(_)) => len >= NOPID_KEEP,
        };
        if over && aside.is_some() {
            if std::fs::remove_file(&path).is_ok() {
                reg.set_spool_offset(&name, None)?;
            }
            continue;
        }
        if over {
            let new = format!("aside-{off}-{now}-{name}.old");
            // A rename replaces a file set aside in the same millisecond: the next pass does it.
            if !spool.join(&new).exists() && std::fs::rename(&path, spool.join(&new)).is_ok() {
                reg.set_spool_offset(&name, None)?;
                reg.set_spool_offset(&new, Some(end))?;
                continue;
            }
        }
        if known != Some(end) {
            reg.set_spool_offset(&name, Some(end))?;
        }
    }
    for name in saved.keys() {
        reg.set_spool_offset(name, None)?;
    }
    events.sort_by_key(|e| e["at"].as_i64().unwrap_or(0));
    let n = events.len();
    for ev in events {
        let Some(agent) = ev["agent"].as_str() else {
            continue;
        };
        let Some(sid) = session_key(agent, &ev) else {
            continue;
        };
        let sid = sid.as_str();
        let mut h = reg.hook_state(agent, sid)?.unwrap_or_default();
        apply(&mut h, &ev);
        reg.put_hook_state(agent, sid, &h)?;
    }
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOPID: &str = "nopid.jsonl";

    struct Alive(&'static [u32]);

    impl Probe for Alive {
        fn info(&self, pid: u32) -> Option<crate::procs::ProcInfo> {
            self.0.contains(&pid).then(|| crate::procs::ProcInfo {
                start: None,
                argv: vec![],
                start_ms: None,
            })
        }
        fn list(&self) -> Vec<(u32, Vec<String>)> {
            vec![]
        }
        fn cwd(&self, _: u32) -> Option<String> {
            None
        }
    }

    fn spooled(tag: &str) -> (std::path::PathBuf, Registry) {
        let d = std::env::temp_dir().join(format!("sb-spool-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        crate::mkdir_private(&d).unwrap();
        let reg = Registry::open(&d).unwrap();
        (d, reg)
    }

    fn event(pid: Option<u32>, name: &str, at: i64) -> Value {
        json!({"agent": "claude", "event": name, "sessionId": "s1", "pid": pid, "at": at})
    }

    fn pass(d: &Path, reg: &Registry, alive: &'static [u32]) -> Result<usize, String> {
        static PASSES: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);
        let n = PASSES.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        pass_at(d, reg, alive, now_ms() + n)
    }

    fn later(d: &Path, reg: &Registry) -> Result<usize, String> {
        pass_at(d, reg, &[], now_ms() + 2 * ASIDE_MS)
    }

    fn pass_at(d: &Path, reg: &Registry, alive: &'static [u32], now: i64) -> Result<usize, String> {
        reg.conn.execute_batch("BEGIN IMMEDIATE").unwrap();
        let r = ingest_at(d, reg, &Alive(alive), now);
        let end = if r.is_ok() { "COMMIT" } else { "ROLLBACK" };
        reg.conn.execute_batch(end).unwrap();
        r
    }

    fn files(d: &Path) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(d.join("spool"))
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    }

    #[test]
    fn an_event_written_while_its_finished_file_goes_is_kept() {
        let (d, reg) = spooled("late");
        append_spool(&d, &event(Some(7), "SubagentStart", 1)).unwrap();
        let open = std::fs::OpenOptions::new()
            .append(true)
            .open(d.join("spool/7.jsonl"))
            .unwrap();
        let now = now_ms();
        assert_eq!(pass_at(&d, &reg, &[], now), Ok(1));
        assert!(set_aside(&files(&d)[0]).is_some());
        let text = format!("{}\n", event(Some(7), "SubagentStart", 2));
        (&open).write_all(text.as_bytes()).unwrap();
        append_spool(&d, &event(Some(7), "SubagentStart", 3)).unwrap();
        assert_eq!(
            pass_at(&d, &reg, &[], now),
            Ok(2),
            "in the same millisecond"
        );
        assert_eq!(files(&d).len(), 2);
        assert_eq!(pass_at(&d, &reg, &[], now + 1), Ok(0));
        assert_eq!(later(&d, &reg), Ok(0));
        assert!(files(&d).is_empty());
        let h = reg.hook_state("claude", "s1").unwrap().unwrap();
        assert_eq!(h.subagents, 3);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn an_event_that_could_not_be_saved_is_applied_by_the_next_pass_and_only_once() {
        let (d, reg) = spooled("retry");
        append_spool(&d, &event(Some(7), "SubagentStart", 1)).unwrap();
        append_spool(&d, &event(Some(7), "SubagentStart", 2)).unwrap();
        reg.conn
            .execute_batch(
                "CREATE TRIGGER full BEFORE INSERT ON hook_state BEGIN SELECT RAISE(ABORT, 'full'); END",
            )
            .unwrap();
        assert!(pass(&d, &reg, &[]).is_err());
        assert_eq!(files(&d).len(), 1);
        reg.conn.execute_batch("DROP TRIGGER full").unwrap();
        assert_eq!(pass(&d, &reg, &[]), Ok(2));
        assert_eq!(pass(&d, &reg, &[]), Ok(0));
        let h = reg.hook_state("claude", "s1").unwrap().unwrap();
        assert_eq!(h.subagents, 2);
        assert_eq!(later(&d, &reg), Ok(0));
        assert!(files(&d).is_empty());
        assert!(reg.spool_offsets().unwrap().is_empty());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_file_that_comes_back_after_a_rename_that_was_not_saved_is_read_whole() {
        let (d, reg) = spooled("rollback");
        append_spool(&d, &event(Some(7), "SubagentStart", 1)).unwrap();
        assert_eq!(pass(&d, &reg, &[7]), Ok(1));
        reg.conn
            .execute_batch(
                "CREATE TRIGGER full BEFORE DELETE ON spool_offsets BEGIN SELECT RAISE(ABORT, 'full'); END",
            )
            .unwrap();
        assert!(pass(&d, &reg, &[]).is_err());
        assert!(set_aside(&files(&d)[0]).is_some());
        reg.conn.execute_batch("DROP TRIGGER full").unwrap();
        append_spool(&d, &event(Some(7), "SubagentStart", 2)).unwrap();
        assert_eq!(pass(&d, &reg, &[]), Ok(1));
        append_spool(&d, &event(Some(7), "SubagentStart", 3)).unwrap();
        assert_eq!(pass(&d, &reg, &[]), Ok(1));
        assert_eq!(pass(&d, &reg, &[]), Ok(0));
        let h = reg.hook_state("claude", "s1").unwrap().unwrap();
        assert_eq!(h.subagents, 3);
        assert_eq!(later(&d, &reg), Ok(0));
        assert!(files(&d).is_empty());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_new_process_with_a_used_pid_starts_its_file_from_the_beginning() {
        let (d, reg) = spooled("reuse");
        append_spool(&d, &event(Some(7), "Stop", 1)).unwrap();
        assert_eq!(pass(&d, &reg, &[7]), Ok(1));
        std::fs::remove_file(d.join("spool/7.jsonl")).unwrap();
        assert_eq!(pass(&d, &reg, &[7]), Ok(0));
        append_spool(&d, &event(Some(7), "UserPromptSubmit", 2)).unwrap();
        append_spool(&d, &event(Some(7), "SubagentStart", 3)).unwrap();
        assert_eq!(pass(&d, &reg, &[7]), Ok(2));
        assert_eq!(files(&d), ["7.jsonl"]);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_large_spool_without_a_pid_is_set_aside_and_removed_without_losing_an_event() {
        let (d, reg) = spooled("nopid");
        let spool = d.join("spool");
        let mut at = 0;
        let mut add = |n: usize| {
            for _ in 0..n {
                at += 1;
                append_spool(&d, &event(None, "SubagentStart", at)).unwrap();
            }
        };
        add(1);
        assert_eq!(pass(&d, &reg, &[]), Ok(1));
        assert_eq!(pass(&d, &reg, &[]), Ok(0));
        assert_eq!(files(&d), [NOPID]);
        let line = std::fs::metadata(spool.join(NOPID)).unwrap().len();
        add((NOPID_KEEP / line) as usize + 1);
        let read = pass(&d, &reg, &[]).unwrap();
        let aside = files(&d);
        assert_eq!(aside.len(), 1);
        assert!(set_aside(&aside[0]).is_some(), "{aside:?}");
        let late = std::fs::OpenOptions::new()
            .append(true)
            .open(spool.join(&aside[0]))
            .unwrap();
        let mut text = event(None, "SubagentStart", 1).to_string();
        text.push('\n');
        (&late).write_all(text.as_bytes()).unwrap();
        add(1);
        assert_eq!(pass(&d, &reg, &[]), Ok(2));
        assert_eq!(later(&d, &reg), Ok(0));
        assert_eq!(files(&d), [NOPID]);
        let h = reg.hook_state("claude", "s1").unwrap().unwrap();
        assert_eq!(h.subagents as usize, read + 3);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn record_keeps_only_allowed_fields() {
        let stdin = br#"{"session_id":"s1","cwd":"/w","hook_event_name":"UserPromptSubmit","prompt":"SECRET","transcript_path":"/t","message":"SECRET"}"#;
        let rec = spool_record(
            "claude",
            "X",
            stdin,
            Some(42),
            |k| (k == "TMUX_PANE").then(|| "%3".into()),
            7,
        );
        let s = rec.to_string();
        assert!(!s.contains("SECRET"));
        assert_eq!(rec["event"], "UserPromptSubmit");
        assert_eq!(rec["sessionId"], "s1");
        assert_eq!(rec["tmuxPane"], "%3");
        assert_eq!(rec["pid"], 42);
        let rec = spool_record("codex", "Stop", b"not json", None, |_| None, 7);
        assert_eq!(rec["event"], "Stop");
        assert!(rec.get("sessionId").is_none());
    }

    #[test]
    fn vibe_events_map_to_line_states_by_session() {
        let rec =
            |stdin: &[u8]| spool_record("vibe", "x", stdin, Some(9), |_| Some("T1".into()), 1);
        let ev = |name: &str, extra: &str| {
            rec(format!(r#"{{"session_id":"v1","parent_session_id":null,"cwd":"/w","transcript_path":"/h/unified/v1","hook_event_name":"{name}"{extra}}}"#).as_bytes())
        };
        let mut h = HookState::default();
        let start = ev(
            "session_start",
            r#","source":"startup","agent_name":"default","model":"m""#,
        );
        assert_eq!(start["event"], "SessionStart");
        assert_eq!(session_key("vibe", &start).as_deref(), Some("v1"));
        let pre = ev(
            "pre_agent",
            r#","agent_name":"default","turn_id":"t","prompt":"hi""#,
        );
        assert_eq!(pre["event"], "UserPromptSubmit");
        apply(&mut h, &pre);
        assert!(h.busy);
        let ask = ev(
            "notification",
            r#","notification_type":"approval_requested","message":"m","tool_name":"file_system.bash""#,
        );
        assert_eq!(ask["event"], "PermissionRequest");
        apply(&mut h, &ask);
        assert!(h.needs_input);
        let tool = ev(
            "post_tool",
            r#","tool_name":"file_system.bash","tool_status":"success""#,
        );
        apply(&mut h, &tool);
        assert!(!h.needs_input && h.busy);
        let q = ev("notification", r#","notification_type":"question_asked""#);
        assert_eq!(q["event"], "Elicitation");
        let done = ev("notification", r#","notification_type":"turn_completed""#);
        assert_eq!(done["event"], "Stop");
        let failed = ev("notification", r#","notification_type":"turn_failed""#);
        assert_eq!(failed["event"], "StopFailure");
        let post = ev("post_agent", r#","agent_name":"default""#);
        assert_eq!(post["event"], "Stop");
        apply(&mut h, &post);
        assert!(!h.busy);
        assert_eq!(
            ev("session_end", r#","reason":"exit""#)["event"],
            "SessionEnd"
        );
    }

    #[test]
    fn an_event_of_a_session_out_of_sight_does_not_say_that_it_is_shown() {
        let rec = |agent: &str, behind: bool, at: i64| {
            let stdin = format!(r#"{{"session_id":"m1","behind":{behind}}}"#);
            spool_record(
                agent,
                "UserPromptSubmit",
                stdin.as_bytes(),
                Some(9),
                |_| None,
                at,
            )
        };
        let mut h = HookState::default();
        apply(&mut h, &rec("maki", true, 5));
        assert!(h.busy && h.pid == Some(9) && h.shown_ms.is_none());
        apply(&mut h, &rec("maki", false, 6));
        apply(&mut h, &rec("maki", true, 7));
        assert_eq!((h.at_ms, h.shown_ms), (7, Some(6)));
        assert!(rec("claude", true, 1).get("behind").is_none());
        let (d, reg) = spooled("behind");
        reg.put_hook_state("maki", "m1", &h).unwrap();
        assert_eq!(
            reg.hook_state("maki", "m1").unwrap().unwrap().shown_ms,
            Some(6)
        );
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn the_options_of_pi_are_kept_without_its_prompt_or_its_key() {
        let stdin = br#"{"session_id":"p1","cwd":"/w","argv":["--tools","read","--api-key","SECRET","SECRET"]}"#;
        let rec = |agent: &str| spool_record(agent, "SessionStart", stdin, Some(9), |_| None, 1);
        assert!(!rec("pi").to_string().contains("SECRET"));
        assert!(rec("claude").get("args").is_none());
        let mut h = HookState::default();
        apply(&mut h, &rec("pi"));
        assert_eq!(h.args, Some(vec!["--tools".into(), "read".into()]));
        let (d, reg) = spooled("args");
        reg.put_hook_state("pi", "p1", &h).unwrap();
        assert_eq!(reg.hook_state("pi", "p1").unwrap().unwrap().args, h.args);
        apply(
            &mut h,
            &json!({"agent": "pi", "event": HEADLESS, "sessionId": "p1", "at": 2}),
        );
        assert!(h.event == HEADLESS && !h.busy);
        assert_eq!(session_key("pi", &rec("pi")).as_deref(), Some("p1"));
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn native_events_map_to_line_states() {
        let rec = |agent: &str, ev: &str, stdin: &[u8]| {
            spool_record(
                agent,
                ev,
                stdin,
                Some(9),
                |k| (k == "OVERSEER_TERM_ID").then(|| "T1".into()),
                1,
            )
        };
        let g = rec(
            "gemini",
            "AfterAgent",
            br#"{"session_id":"g1","hook_event_name":"AfterAgent"}"#,
        );
        assert_eq!(g["event"], "Stop");
        assert_eq!(session_key("gemini", &g).as_deref(), Some("g1"));
        let c = rec("copilot", "userPromptSubmitted", br#"{"sessionId":"c1"}"#);
        assert_eq!(c["event"], "UserPromptSubmit");
        assert_eq!(session_key("copilot", &c).as_deref(), Some("term:T1"));
        let n = rec(
            "copilot",
            "notification",
            br#"{"hook_event_name":"Notification","notification_type":"permission_prompt"}"#,
        );
        assert_eq!(n["event"], "Notification");
        let done = rec(
            "copilot",
            "notification",
            br#"{"hook_event_name":"Notification","notification_type":"agent_completed"}"#,
        );
        assert_eq!(done["event"], "Stop");
        let k = rec(
            "cursor",
            "stop",
            br#"{"hook_event_name":"stop","conversation_id":"x"}"#,
        );
        assert_eq!(k["event"], "Stop");
        let o = rec(
            "opencode",
            "PermissionRequest",
            br#"{"session_id":"ses_1"}"#,
        );
        assert_eq!(session_key("opencode", &o).as_deref(), Some("term:T1"));
        let mut h = HookState::default();
        apply(&mut h, &rec("cursor", "beforeSubmitPrompt", b"{}"));
        assert!(h.busy);
        apply(&mut h, &o);
        assert!(h.needs_input);
        apply(&mut h, &k);
        assert!(!h.busy && !h.needs_input);
        let none = spool_record("amp", "Stop", b"{}", None, |_| None, 1);
        assert_eq!(session_key("amp", &none), None);
    }

    #[test]
    fn a_lost_subagent_stop_is_cleared_by_stop_never_but_by_session_end_and_start() {
        let ev = |e: &str| json!({"event": e, "at": 1});
        let mut h = HookState::default();
        for e in ["UserPromptSubmit", "SubagentStart", "TaskCreated", "Stop"] {
            apply(&mut h, &ev(e));
        }
        assert!(!h.busy && h.subagents == 1 && h.tasks == 1);
        let mut again = h.clone();
        apply(&mut again, &ev("SessionStart"));
        assert!(again.subagents == 0 && again.tasks == 0);
        apply(&mut h, &ev("SessionEnd"));
        assert!(h.subagents == 0 && h.tasks == 0);
    }

    #[test]
    fn events_drive_state() {
        let mut h = HookState::default();
        let ev = |e: &str, at: i64| json!({"event": e, "at": at});
        apply(&mut h, &ev("SessionStart", 1));
        apply(&mut h, &ev("UserPromptSubmit", 2));
        assert!(h.busy);
        apply(&mut h, &ev("SubagentStart", 3));
        apply(&mut h, &ev("PermissionRequest", 4));
        assert!(h.needs_input && h.subagents == 1);
        apply(&mut h, &ev("SubagentStop", 5));
        apply(&mut h, &ev("Stop", 6));
        assert!(!h.busy && !h.needs_input && h.subagents == 0);
        apply(
            &mut h,
            &json!({"event": "Notification", "at": 7, "notificationType": "idle_prompt"}),
        );
        assert!(!h.needs_input);
        apply(&mut h, &ev("Notification", 8));
        assert!(h.needs_input);
        assert_eq!(h.at_ms, 8);
    }

    #[test]
    fn answered_permission_clears_needs_input_while_turn_runs() {
        let ev = |e: &str| json!({"event": e, "at": 1});
        for after in ["PostToolUse", "PostToolUseFailure"] {
            let mut h = HookState::default();
            apply(&mut h, &ev("UserPromptSubmit"));
            apply(&mut h, &ev("PermissionRequest"));
            apply(
                &mut h,
                &json!({"event": "Notification", "at": 1, "notificationType": "permission_prompt"}),
            );
            assert!(h.needs_input);
            apply(&mut h, &ev(after));
            assert!(h.busy && !h.needs_input, "{after}");
        }
    }

    #[test]
    fn codex_installs_post_tool_use_to_clear_permission_waits() {
        assert!(CODEX_EVENTS.contains(&"PostToolUse"));

        let mut h = HookState::default();
        apply(&mut h, &json!({"event": "UserPromptSubmit", "at": 1}));
        apply(&mut h, &json!({"event": "PermissionRequest", "at": 2}));
        assert!(h.needs_input);

        apply(&mut h, &json!({"event": "PostToolUse", "at": 3}));
        assert!(h.busy && !h.needs_input);
    }

    #[test]
    fn claude_hooks_report_tool_completion() {
        assert!(CLAUDE_EVENTS.contains(&"PostToolUse"));
        assert!(CLAUDE_EVENTS.contains(&"PostToolUseFailure"));
    }
}
