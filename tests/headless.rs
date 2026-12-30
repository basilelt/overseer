mod common;

use common::{die_with_parent, enc_uri_component, read_events, App, Reap};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn cwd(app: &App) -> String {
    app.fx.wt.to_string_lossy().into_owned()
}

fn entry(app: &App, sid: &str, entrypoint: Option<&str>) -> String {
    let mut e = json!({
        "type": "user", "sessionId": sid, "cwd": cwd(app), "gitBranch": "feature/AS-42-board",
        "timestamp": "2026-01-01T10:00:00.000Z", "message": {"role": "user", "content": "go"},
    });
    if let Some(p) = entrypoint {
        e["entrypoint"] = json!(p);
    }
    format!("{e}\n")
}

fn transcript_path(app: &App, sid: &str) -> PathBuf {
    app.fx
        .base
        .join(format!("home/.claude/projects/p/{sid}.jsonl"))
}

fn transcript(app: &App, sid: &str, entrypoints: &[Option<&str>]) {
    let text: String = entrypoints.iter().map(|p| entry(app, sid, *p)).collect();
    std::fs::write(transcript_path(app, sid), text).unwrap();
}

fn run_claude(app: &App, sid: &str, args: &[&str], lazy: bool) -> Reap {
    run_claude_as(app, sid, args, lazy, None)
}

fn run_claude_as(
    app: &App,
    sid: &str,
    args: &[&str],
    lazy: bool,
    entrypoint: Option<&str>,
) -> Reap {
    let stub = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/stubs/claude");
    let mut c = Command::new(stub);
    app.fx.env(&mut c);
    c.args(args)
        .current_dir(&app.fx.wt)
        .env("SB_STUB_SESSION", sid)
        .env("SB_STUB_LOG", app.fx.base.join("stub.log"))
        .env("SB_BIN", env!("CARGO_BIN_EXE_overseer"))
        .env_remove("CLAUDE_CODE_ENTRYPOINT")
        .envs(entrypoint.map(|e| ("CLAUDE_CODE_ENTRYPOINT", e)))
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if lazy {
        c.env("SB_STUB_LAZY", "1");
    }
    die_with_parent(&mut c);
    let child = Reap::spawn(&mut c);
    let file = app
        .fx
        .base
        .join(format!("home/.claude/sessions/{}.json", child.0.id()));
    wait_until(|| std::fs::read_to_string(&file).is_ok_and(|s| s.ends_with("}\n")));
    child
}

fn wait_until(mut f: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(20);
    while !f() {
        assert!(Instant::now() < end, "timed out");
        std::thread::sleep(Duration::from_millis(25));
    }
}

fn lines(app: &App) -> Vec<Value> {
    app.ok("GET", "/v1/lines?all=true", Value::Null)
        .as_array()
        .unwrap()
        .clone()
}

fn sessions(app: &App) -> Vec<String> {
    let mut ids: Vec<String> = lines(app)
        .iter()
        .map(|l| l["line"]["agentSessionId"].as_str().unwrap().to_string())
        .collect();
    ids.sort();
    ids
}

fn shows(app: &App, want: &[&str]) {
    let end = Instant::now() + Duration::from_secs(20);
    while sessions(app) != want {
        if Instant::now() > end {
            assert_eq!(sessions(app), want);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn line_id(app: &App, sid: &str) -> String {
    lines(app)
        .iter()
        .find(|l| l["line"]["agentSessionId"] == sid)
        .map(|l| l["line"]["id"].as_str().unwrap().to_string())
        .unwrap_or_else(|| panic!("no line for {sid}"))
}

fn task_lines(app: &App) -> Vec<String> {
    app.ok("GET", "/v1/tasks", Value::Null)
        .as_array()
        .or_else(|| None)
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|t| t["lineId"].as_str().map(str::to_string))
        .collect()
}

#[test]
fn headless_transcripts_get_no_row_and_interactive_ones_keep_theirs() {
    let app = App::new("headless-files", json!({}));
    transcript(&app, "typed-cli", &[Some("cli")]);
    transcript(&app, "typed-vscode", &[Some("claude-vscode")]);
    transcript(&app, "typed-desktop", &[Some("claude-desktop")]);
    transcript(&app, "old", &[None]);
    transcript(&app, "resumed", &[Some("sdk-cli"), Some("cli")]);
    transcript(&app, "typed-then-scripted", &[Some("cli"), Some("sdk-cli")]);
    transcript(&app, "old-then-scripted", &[None, Some("sdk-cli")]);
    transcript(
        &app,
        "resumed-then-scripted",
        &[Some("sdk-cli"), Some("cli"), Some("sdk-cli")],
    );
    transcript(&app, "run-cli", &[Some("sdk-cli"), Some("sdk-cli")]);
    transcript(&app, "run-ts", &[Some("sdk-ts")]);
    let mut big = entry(&app, "big-resumed", Some("sdk-cli")).repeat(2000);
    big.push_str(&entry(&app, "big-resumed", Some("cli")));
    assert!(big.len() > 256 * 1024);
    std::fs::write(transcript_path(&app, "big-resumed"), big).unwrap();
    shows(
        &app,
        &[
            "big-resumed",
            "old",
            "old-then-scripted",
            "resumed",
            "resumed-then-scripted",
            "typed-cli",
            "typed-desktop",
            "typed-then-scripted",
            "typed-vscode",
        ],
    );
}

#[test]
fn headless_processes_get_no_row_next_to_a_terminal_session() {
    let app = App::new("headless-live", json!({}));
    let _typed = run_claude(&app, "typed", &[], false);
    let _a = run_claude(&app, "run-a", &["-p", "go"], false);
    let _b = run_claude(&app, "run-b", &["-p", "go"], false);
    let _early = run_claude(&app, "run-early", &["-p", "go"], true);
    shows(&app, &["typed"]);
    assert!(lines(&app)[0]["local"]["pid"].is_u64());
    for t in task_lines(&app) {
        assert_eq!(t, line_id(&app, "typed"));
    }
}

#[test]
fn a_headless_session_resumed_in_a_terminal_shows_before_its_first_new_message() {
    let app = App::new("headless-resume", json!({}));
    transcript(&app, "run", &[Some("sdk-cli")]);
    transcript(&app, "typed", &[Some("cli")]);
    shows(&app, &["typed"]);
    let _tui = run_claude(&app, "run", &["--resume", "run"], true);
    shows(&app, &["run", "typed"]);
}

#[test]
fn a_terminal_session_that_inherited_an_sdk_entrypoint_stays_listed_after_it_ends() {
    let app = App::new("headless-inherited", json!({}));
    let tui = run_claude_as(&app, "typed", &["--model", "opus"], false, Some("sdk-ts"));
    shows(&app, &["typed"]);
    let id = line_id(&app, "typed");
    drop(tui);
    wait_until(|| lines(&app).iter().all(|l| l["local"]["pid"].is_null()));
    shows(&app, &["typed"]);
    assert_eq!(line_id(&app, "typed"), id);
}

#[test]
fn a_program_resuming_an_open_session_adds_no_second_row() {
    let app = App::new("headless-dup", json!({}));
    let tui = run_claude(&app, "typed", &[], false);
    let _run = run_claude(&app, "typed", &["-p", "go"], false);
    shows(&app, &["typed"]);
    let got = lines(&app);
    assert_eq!(got.len(), 1, "{got:?}");
    assert_eq!(got[0]["local"]["pid"], tui.0.id());
    assert_eq!(got[0]["local"]["duplicate"], false);
}

#[test]
fn a_headless_session_in_an_overseer_terminal_stays_listed() {
    let app = App::new("headless-term", json!({}));
    let sid = "dddddddd-0000-4000-8000-0000000000aa";
    app.ok(
        "POST",
        "/v1/terms",
        json!({"cwd": cwd(&app), "cmd": ["claude", "-p", "--session-id", sid], "cols": 100, "rows": 30}),
    );
    shows(&app, &[sid]);
}

#[test]
fn a_headless_run_overseer_started_stays_listed_after_its_terminal_ends() {
    let app = App::new("headless-term-ended", json!({}));
    let term = app.ok(
        "POST",
        "/v1/terms",
        json!({"cwd": cwd(&app), "cmd": ["claude", "-p"], "cols": 100, "rows": 30}),
    );
    wait_until(|| sessions(&app).len() == 1);
    let id = lines(&app)[0]["line"]["id"].clone();
    let path = format!("/v1/terms/{}", term["id"].as_str().unwrap());
    app.ok("POST", &format!("{path}/kill"), Value::Null);
    wait_until(|| app.req("DELETE", &path, Value::Null).0 == 200);
    wait_until(|| lines(&app).iter().all(|l| l["local"]["pid"].is_null()));
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(lines(&app)[0]["line"]["id"], id);
}

#[test]
fn rows_an_older_daemon_made_for_headless_runs_go_away_with_their_tasks() {
    let app = App::new("headless-leaked", json!({}));
    let now = overseer::util::format_rfc3339(overseer::util::now_ms());
    let fresh = |sid: &str, entrypoint: Option<&str>| {
        let mut e: Value = serde_json::from_str(&entry(&app, sid, entrypoint)).unwrap();
        e["timestamp"] = json!(now);
        std::fs::write(transcript_path(&app, sid), format!("{e}\n")).unwrap();
    };
    fresh("leaked", None);
    fresh("renamed", None);
    wait_until(|| task_lines(&app).len() == 2);
    let (leaked, renamed) = (line_id(&app, "leaked"), line_id(&app, "renamed"));
    app.ok(
        "PUT",
        &format!("/v1/lines/{renamed}/title"),
        json!({"title": "keep me"}),
    );
    fresh("leaked", Some("sdk-cli"));
    fresh("renamed", Some("sdk-cli"));
    shows(&app, &["renamed"]);
    wait_until(|| !task_lines(&app).contains(&leaked));
    assert_eq!(task_lines(&app), [renamed]);
}

#[test]
fn headless_runs_still_count_in_usage_under_their_project() {
    let app = App::new("headless-usage", json!({}));
    let now = overseer::util::format_rfc3339(overseer::util::now_ms());
    let line = json!({
        "type": "assistant", "sessionId": "run", "cwd": cwd(&app), "timestamp": now,
        "entrypoint": "sdk-cli", "requestId": "r1",
        "message": {"id": "m1", "role": "assistant", "model": "claude-opus-4-1",
            "usage": {"input_tokens": 1234, "output_tokens": 5}},
    });
    std::fs::write(transcript_path(&app, "run"), format!("{line}\n")).unwrap();
    let mut got = Value::Null;
    wait_until(|| {
        got = app.ok("GET", "/v1/usage?range=today&by=project", Value::Null);
        got.to_string().contains("1234")
    });
    assert!(got.to_string().contains("\"project\":\"board\""), "{got}");
}

fn rollout(app: &App, id: &str, source: &str) {
    let dir = app.fx.base.join("home/.codex/sessions/2026/01/01");
    std::fs::create_dir_all(&dir).unwrap();
    let meta = json!({"type": "session_meta", "payload": {
        "id": id, "cwd": cwd(app), "timestamp": "2026-01-01T10:00:00.000Z", "source": source,
    }});
    std::fs::write(
        dir.join(format!("rollout-2026-01-01T10-00-00-{id}.jsonl")),
        format!("{meta}\n"),
    )
    .unwrap();
}

#[test]
fn codex_exec_threads_get_no_row() {
    let app = App::new("headless-codex", json!({}));
    rollout(&app, "01a00000-0000-7000-8000-000000000001", "cli");
    rollout(&app, "01a00000-0000-7000-8000-000000000002", "vscode");
    rollout(&app, "01a00000-0000-7000-8000-000000000003", "exec");
    shows(
        &app,
        &[
            "01a00000-0000-7000-8000-000000000001",
            "01a00000-0000-7000-8000-000000000002",
        ],
    );
}

fn removed(id: &str) -> [String; 2] {
    [
        "event: line.removed".to_string(),
        format!("\"lineId\":\"{id}\""),
    ]
}

#[test]
fn a_vanished_session_is_announced_and_closing_it_says_no_line_matches() {
    let app = App::new("headless-removed", json!({}));
    transcript(&app, "stays", &[Some("cli")]);
    transcript(&app, "goes", &[Some("cli")]);
    shows(&app, &["goes", "stays"]);
    let id = line_id(&app, "goes");
    let (mut s, mut buf) = app.events(Duration::from_secs(10));
    std::fs::remove_file(transcript_path(&app, "goes")).unwrap();
    let want = removed(&id);
    read_events(
        &mut s,
        &mut buf,
        &[&want[0], &want[1]],
        Duration::from_secs(20),
    );
    assert_eq!(buf.matches("event: line.removed").count(), 1, "{buf}");
    for query in ["", "?dryRun=false"] {
        let (code, v) = app.req(
            "POST",
            &format!("/v1/lines/{}/close{query}", enc_uri_component(&id)),
            Value::Null,
        );
        assert_eq!(code, 404, "{v}");
        assert!(v.to_string().contains("no line matches"), "{v}");
    }
}

#[cfg(unix)]
#[test]
fn an_unreadable_folder_removes_no_row() {
    use std::os::unix::fs::PermissionsExt;
    let app = App::new("headless-unreadable", json!({}));
    transcript(&app, "kept", &[Some("cli")]);
    shows(&app, &["kept"]);
    let dir = app.fx.base.join("home/.claude/projects/p");
    let (mut s, mut buf) = app.events(Duration::from_secs(10));
    let mode = |m| std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(m)).unwrap();
    mode(0o000);
    let locked = std::fs::read_dir(&dir).is_err();
    shows(&app, if locked { &[] } else { &["kept"] });
    let end = Instant::now() + Duration::from_secs(4);
    let mut chunk = [0u8; 4096];
    while Instant::now() < end {
        if let Ok(n) = std::io::Read::read(&mut s, &mut chunk) {
            buf.push_str(&String::from_utf8_lossy(&chunk[..n]));
        }
    }
    assert!(!buf.contains("line.removed"), "{buf}");
    mode(0o755);
    if locked {
        read_events(
            &mut s,
            &mut buf,
            &["event: line.updated"],
            Duration::from_secs(20),
        );
        shows(&app, &["kept"]);
    }
    assert!(!buf.contains("line.removed"), "{buf}");
}

#[test]
fn a_missing_projects_folder_removes_no_row() {
    let app = App::new("headless-unmounted", json!({}));
    transcript(&app, "kept", &[Some("cli")]);
    shows(&app, &["kept"]);
    let (mut s, mut buf) = app.events(Duration::from_secs(10));
    let dir = app.fx.base.join("home/.claude/projects");
    let away = app.fx.base.join("home/.claude/away");
    std::fs::rename(&dir, &away).unwrap();
    shows(&app, &[]);
    std::thread::sleep(Duration::from_secs(3));
    std::fs::rename(&away, &dir).unwrap();
    read_events(
        &mut s,
        &mut buf,
        &["event: line.updated"],
        Duration::from_secs(20),
    );
    assert!(!buf.contains("line.removed"), "{buf}");
}

#[test]
fn headless_runs_started_inside_an_overseer_terminal_get_no_row() {
    let app = App::new("headless-child", json!({}));
    transcript(&app, "marker", &[Some("cli")]);
    let script = "SB_STUB_SESSION=child claude -p go; true";
    app.ok(
        "POST",
        "/v1/terms",
        json!({"cwd": cwd(&app), "cmd": ["sh", "-c", script], "cols": 100, "rows": 30}),
    );
    let sessions_dir = app.fx.base.join("home/.claude/sessions");
    wait_until(|| std::fs::read_dir(&sessions_dir).is_ok_and(|d| d.count() == 1));
    let end = Instant::now() + Duration::from_secs(3);
    while Instant::now() < end {
        assert!(!sessions(&app).contains(&"child".to_string()));
        std::thread::sleep(Duration::from_millis(100));
    }
    shows(&app, &["marker"]);
    let terms = app.ok("GET", "/v1/terms", Value::Null);
    assert!(terms[0]["lineId"].is_null(), "{terms}");
}
