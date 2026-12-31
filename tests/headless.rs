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

fn recent(app: &App, sid: &str, entrypoint: Option<&str>) {
    let mut e: Value = serde_json::from_str(&entry(app, sid, entrypoint)).unwrap();
    e["timestamp"] = json!(overseer::util::format_rfc3339(overseer::util::now_ms()));
    std::fs::write(transcript_path(app, sid), format!("{e}\n")).unwrap();
}

fn drain(s: &mut std::os::unix::net::UnixStream, buf: &mut String, secs: u64) {
    let end = Instant::now() + Duration::from_secs(secs);
    let mut chunk = [0u8; 4096];
    while Instant::now() < end {
        if let Ok(n) = std::io::Read::read(s, &mut chunk) {
            buf.push_str(&String::from_utf8_lossy(&chunk[..n]));
        }
    }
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
    let script =
        "CLAUDE_CODE_ENTRYPOINT=sdk-ts SB_STUB_SESSION=typed claude --model opus; exec sleep 60";
    app.ok(
        "POST",
        "/v1/terms",
        json!({"cwd": cwd(&app), "cmd": ["sh", "-c", script], "cols": 100, "rows": 30}),
    );
    shows(&app, &["typed"]);
    let id = line_id(&app, "typed");
    let pid = lines(&app)[0]["local"]["pid"].as_i64().unwrap() as i32;
    std::thread::sleep(Duration::from_secs(1));
    unsafe { libc::kill(pid, libc::SIGTERM) };
    wait_until(|| lines(&app).iter().all(|l| l["local"]["pid"].is_null()));
    shows(&app, &["typed"]);
    assert_eq!(line_id(&app, "typed"), id);
}

#[cfg(target_os = "linux")]
#[test]
fn a_run_with_its_output_redirected_is_headless_without_a_print_flag() {
    let app = App::new("headless-piped", json!({}));
    transcript(&app, "typed", &[Some("cli")]);
    let _run = run_claude_as(&app, "piped", &["go"], false, Some("sdk-cli"));
    std::thread::sleep(Duration::from_secs(2));
    shows(&app, &["typed"]);
}

#[test]
fn a_headless_fork_leaves_the_forked_session_and_its_task_alone() {
    let app = App::new("headless-fork", json!({}));
    recent(&app, "typed", Some("cli"));
    wait_until(|| task_lines(&app).len() == 1);
    let task = app.ok("GET", "/v1/tasks", Value::Null)[0]["id"].clone();
    let (mut s, mut buf) = app.events(Duration::from_secs(10));
    let args = [
        "-p",
        "go",
        "--resume",
        "typed",
        "--fork-session",
        "--session-id",
        "forked",
    ];
    let run = run_claude(&app, "forked", &args, false);
    drain(&mut s, &mut buf, 4);
    shows(&app, &["typed"]);
    drop(run);
    drain(&mut s, &mut buf, 3);
    shows(&app, &["typed"]);
    assert_eq!(app.ok("GET", "/v1/tasks", Value::Null)[0]["id"], task);
    assert!(!buf.contains("task.deleted"), "{buf}");
    assert!(!buf.contains("line.removed"), "{buf}");
}

#[test]
fn a_leaked_row_whose_task_the_user_edited_stays() {
    let app = App::new("headless-edited", json!({}));
    recent(&app, "leaked", None);
    wait_until(|| task_lines(&app).len() == 1);
    let task = app.ok("GET", "/v1/tasks", Value::Null)[0]["id"].clone();
    app.ok(
        "PATCH",
        &format!("/v1/tasks/{}", task.as_str().unwrap()),
        json!({"description": "my own notes"}),
    );
    recent(&app, "leaked", Some("sdk-cli"));
    std::thread::sleep(Duration::from_secs(3));
    shows(&app, &["leaked"]);
    assert_eq!(app.ok("GET", "/v1/tasks", Value::Null)[0]["id"], task);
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
        json!({"cwd": cwd(&app), "cmd": ["sh", "-c", "SB_STUB_SESSION=own exec claude -p"], "cols": 100, "rows": 30}),
    );
    shows(&app, &["own"]);
    let id = line_id(&app, "own");
    let path = format!("/v1/terms/{}", term["id"].as_str().unwrap());
    app.ok("POST", &format!("{path}/kill"), json!({"confirm": true}));
    wait_until(|| app.req("DELETE", &path, Value::Null).0 == 200);
    wait_until(|| lines(&app).iter().all(|l| l["local"]["pid"].is_null()));
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(line_id(&app, "own"), id);
}

#[test]
fn rows_an_older_daemon_made_for_headless_runs_go_away_with_their_tasks() {
    let app = App::new("headless-leaked", json!({}));
    recent(&app, "leaked", None);
    recent(&app, "renamed", None);
    wait_until(|| task_lines(&app).len() == 2);
    let (leaked, renamed) = (line_id(&app, "leaked"), line_id(&app, "renamed"));
    app.ok(
        "PUT",
        &format!("/v1/lines/{renamed}/title"),
        json!({"title": "keep me"}),
    );
    recent(&app, "leaked", Some("sdk-cli"));
    recent(&app, "renamed", Some("sdk-cli"));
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

fn rollout(app: &App, id: &str, source: &str) -> PathBuf {
    let dir = app.fx.base.join("home/.codex/sessions/2026/01/01");
    std::fs::create_dir_all(&dir).unwrap();
    let meta = json!({"type": "session_meta", "payload": {
        "id": id, "cwd": cwd(app), "timestamp": "2026-01-01T10:00:00.000Z", "source": source,
    }});
    let path = dir.join(format!("rollout-2026-01-01T10-00-00-{id}.jsonl"));
    std::fs::write(&path, format!("{meta}\n")).unwrap();
    path
}

const CODEX_TYPED: &str = "01a00000-0000-7000-8000-000000000001";
const CODEX_OTHER: &str = "01a00000-0000-7000-8000-000000000002";
const CODEX_EXEC: &str = "01a00000-0000-7000-8000-000000000003";

fn codex_run(app: &App, args: &[&str]) -> Reap {
    let mut c = Command::new(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/stubs/codex"));
    app.fx.env(&mut c);
    c.args(args)
        .current_dir(&app.fx.wt)
        .env("CODEX_HOME", app.fx.base.join("home/.codex"))
        .env("SB_STUB_LOG", app.fx.base.join("stub.log"))
        .env("SB_BIN", env!("CARGO_BIN_EXE_overseer"))
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    die_with_parent(&mut c);
    Reap::spawn(&mut c)
}

#[test]
fn an_open_codex_resume_does_not_adopt_an_exec_run() {
    let app = App::new("headless-codex-resume", json!({}));
    rollout(&app, CODEX_TYPED, "cli");
    shows(&app, &[CODEX_TYPED]);
    let tui = codex_run(&app, &["resume"]);
    let owned = || lines(&app)[0]["local"]["pid"] == tui.0.id();
    wait_until(owned);
    std::thread::sleep(Duration::from_secs(3));
    rollout(&app, CODEX_EXEC, "exec");
    std::thread::sleep(Duration::from_secs(3));
    shows(&app, &[CODEX_TYPED]);
    assert!(owned());
}

#[cfg(unix)]
#[test]
fn a_codex_session_read_after_a_failed_open_is_not_removed() {
    use std::os::unix::fs::PermissionsExt;
    let app = App::new("headless-codex-open", json!({}));
    let path = rollout(&app, CODEX_TYPED, "cli");
    shows(&app, &[CODEX_TYPED]);
    let (mut s, mut buf) = app.events(Duration::from_secs(10));
    let mode = |m| std::fs::set_permissions(&path, std::fs::Permissions::from_mode(m)).unwrap();
    mode(0o000);
    rollout(&app, CODEX_OTHER, "cli");
    drain(&mut s, &mut buf, 4);
    mode(0o644);
    shows(&app, &[CODEX_TYPED, CODEX_OTHER]);
    assert!(!buf.contains("line.removed"), "{buf}");
}

#[test]
fn a_line_missing_for_one_scan_is_sent_again() {
    let app = App::new("headless-blink", json!({}));
    transcript(&app, "kept", &[Some("cli")]);
    shows(&app, &["kept"]);
    let (mut s, mut buf) = app.events(Duration::from_secs(10));
    let away = app.fx.base.join("away.jsonl");
    std::fs::rename(transcript_path(&app, "kept"), &away).unwrap();
    wait_until(|| sessions(&app).is_empty());
    std::fs::rename(&away, transcript_path(&app, "kept")).unwrap();
    let line = ["event: line.updated", "event: line.created"];
    let end = Instant::now() + Duration::from_secs(10);
    while !line.iter().any(|e| buf.contains(e)) {
        assert!(Instant::now() < end, "{buf}");
        drain(&mut s, &mut buf, 1);
    }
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
    drain(&mut s, &mut buf, 4);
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

#[test]
fn a_row_is_kept_for_the_workspace_the_user_moved_it_to_not_the_one_of_its_terminal() {
    let app = App::new("headless-workspace", json!({}));
    recent(&app, "leaked", None);
    recent(&app, "moved", None);
    recent(&app, "typed", Some("cli"));
    wait_until(|| task_lines(&app).len() == 3);
    let w = app.ok("POST", "/v1/workspaces", json!({"path": cwd(&app)}))["id"].clone();
    let db = rusqlite::Connection::open(app.fx.base.join("state/overseer.db")).unwrap();
    db.busy_timeout(Duration::from_secs(10)).unwrap();
    let set = "UPDATE lines SET workspace_id = ?1 WHERE session_id IN ('leaked', 'typed')";
    assert_eq!(db.execute(set, [w.as_str().unwrap()]).unwrap(), 2);
    app.ok(
        "PUT",
        &format!(
            "/v1/lines/{}/workspace",
            enc_uri_component(&line_id(&app, "moved"))
        ),
        json!({"workspaceId": w}),
    );
    recent(&app, "leaked", Some("sdk-cli"));
    recent(&app, "moved", Some("sdk-cli"));
    shows(&app, &["moved", "typed"]);
    for l in lines(&app) {
        assert_eq!(l["local"]["workspaceId"], w, "{l}");
    }
}

fn codex_thread(app: &App, id: &str, extra: Value) {
    let path = rollout(app, id, "cli");
    let mut meta: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    for (k, v) in extra.as_object().unwrap() {
        meta["payload"][k] = v.clone();
    }
    std::fs::write(&path, format!("{meta}\n")).unwrap();
}

const CODEX_SUB: &str = "01a00000-0000-7000-8000-000000000004";

#[test]
fn codex_sub_agents_get_no_row_whether_or_not_their_parent_is_known() {
    let app = App::new("headless-codex-sub", json!({}));
    let spawned = |parent: &str| {
        json!({
            "source": {"subagent": {"thread_spawn": {"parent_thread_id": parent, "depth": 1}}},
            "thread_source": "subagent",
        })
    };
    codex_thread(&app, CODEX_TYPED, json!({"thread_source": "user"}));
    codex_thread(&app, CODEX_OTHER, json!({"forked_from_id": CODEX_TYPED}));
    codex_thread(&app, CODEX_SUB, spawned(CODEX_TYPED));
    let others = [
        json!({"source": {"subagent": "review"}}),
        json!({"source": {"subagent": {"other": "guardian"}}, "thread_source": "guardian_review"}),
        json!({"source": "cli", "thread_source": "subagent"}),
        json!({"source": {"internal": "memory_consolidation"}}),
        spawned("01a00000-0000-7000-8000-0000000000ff"),
    ];
    for (i, extra) in others.into_iter().enumerate() {
        codex_thread(
            &app,
            &format!("01a00000-0000-7000-8000-0000000000a{i}"),
            extra,
        );
    }
    shows(&app, &[CODEX_TYPED, CODEX_OTHER]);
}

fn codex_db(app: &App, rows: &[(&str, &str)]) {
    let dir = app.fx.base.join("home/.codex");
    std::fs::create_dir_all(&dir).unwrap();
    let mut db = rusqlite::Connection::open(dir.join("state_5.sqlite")).unwrap();
    let tx = db.transaction().unwrap();
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS threads (id TEXT PRIMARY KEY, rollout_path TEXT, created_at INTEGER,
           updated_at INTEGER, source TEXT, cwd TEXT, title TEXT, archived INTEGER, git_branch TEXT)",
    )
    .unwrap();
    let now = overseer::util::now_ms() / 1000;
    for (id, source) in rows {
        tx.execute(
            "INSERT OR REPLACE INTO threads VALUES (?1, ?2, ?3, ?3, ?4, ?5, ?1, 0, NULL)",
            rusqlite::params![
                id,
                dir.join(format!("sessions/rollout-{id}.jsonl.zst"))
                    .to_string_lossy(),
                now,
                source,
                cwd(app)
            ],
        )
        .unwrap();
    }
    tx.commit().unwrap();
}

#[test]
fn rows_of_codex_sub_agents_with_a_compressed_rollout_go_away_with_their_tasks() {
    let app = App::new("headless-codex-db", json!({}));
    let review = CODEX_OTHER;
    codex_db(
        &app,
        &[(CODEX_TYPED, "cli"), (CODEX_SUB, "cli"), (review, "cli")],
    );
    wait_until(|| task_lines(&app).len() == 3);
    let typed = line_id(&app, CODEX_TYPED);
    app.ok(
        "PUT",
        &format!("/v1/lines/{typed}/title"),
        json!({"title": "my session"}),
    );
    let spawn =
        json!({"subagent": {"thread_spawn": {"parent_thread_id": CODEX_TYPED}}}).to_string();
    let source = r#"{"subagent":"review"}"#;
    codex_db(&app, &[(CODEX_SUB, &spawn), (review, source)]);
    shows(&app, &[CODEX_TYPED]);
    assert_eq!(line_id(&app, CODEX_TYPED), typed);
    assert_eq!(lines(&app)[0]["local"]["titleOverride"], "my session");
    wait_until(|| task_lines(&app).len() == 1);
    assert_eq!(task_lines(&app), [typed]);
}

#[test]
fn a_codex_session_missing_from_a_torn_or_late_database_keeps_its_row_and_task() {
    let app = App::new("headless-codex-late", json!({}));
    rollout(&app, CODEX_TYPED, "cli");
    let spawn =
        json!({"subagent": {"thread_spawn": {"parent_thread_id": CODEX_TYPED}}}).to_string();
    codex_db(&app, &[(CODEX_TYPED, "cli"), (CODEX_SUB, &spawn)]);
    wait_until(|| task_lines(&app).len() == 1);
    let task = app.ok("GET", "/v1/tasks", Value::Null)[0]["id"].clone();
    let db = rusqlite::Connection::open(app.fx.base.join("home/.codex/state_5.sqlite")).unwrap();
    db.execute("DELETE FROM threads WHERE id = ?1", [CODEX_TYPED])
        .unwrap();
    std::thread::sleep(Duration::from_secs(3));
    shows(&app, &[CODEX_TYPED]);
    assert_eq!(app.ok("GET", "/v1/tasks", Value::Null)[0]["id"], task);
}

#[test]
fn a_damaged_codex_database_costs_no_session_its_row_or_task() {
    let app = App::new("headless-codex-damaged", json!({}));
    let spawn =
        json!({"subagent": {"thread_spawn": {"parent_thread_id": CODEX_TYPED}}}).to_string();
    let filler: Vec<String> = (0..600).map(|i| format!("filler-{i:0>60}")).collect();
    let mut rows = vec![(CODEX_SUB, spawn.as_str())];
    rows.extend(filler.iter().map(|f| (f.as_str(), "exec")));
    rows.push((CODEX_TYPED, "cli"));
    codex_db(&app, &rows);
    shows(&app, &[CODEX_TYPED]);
    wait_until(|| task_lines(&app).len() == 1);
    let task = app.ok("GET", "/v1/tasks", Value::Null)[0]["id"].clone();
    let path = app.fx.base.join("home/.codex/state_5.sqlite");
    let good = std::fs::read(&path).unwrap();
    let middle = filler[300].as_bytes();
    let page = good
        .chunks(4096)
        .rposition(|p| p[0] == 0x0d && p.windows(middle.len()).any(|w| w == middle))
        .unwrap();
    let mut bad = good.clone();
    bad[page * 4096..(page + 1) * 4096].fill(0xff);
    std::fs::write(&path, bad).unwrap();
    std::thread::sleep(Duration::from_secs(3));
    shows(&app, &[CODEX_TYPED]);
    assert_eq!(app.ok("GET", "/v1/tasks", Value::Null)[0]["id"], task);
}

fn teammate(app: &App, sid: &str, lead: &str) -> String {
    let mut e: Value = serde_json::from_str(&entry(app, sid, Some("cli"))).unwrap();
    e["message"]["content"] = json!(format!(
        "<teammate-message teammate_id=\"{lead}\">\ngo\n</teammate-message>"
    ));
    format!("{e}\n")
}

fn typed(app: &App, sid: &str) -> String {
    let mut e: Value = serde_json::from_str(&entry(app, sid, Some("cli"))).unwrap();
    e["origin"] = json!({"kind": "human"});
    format!("{e}\n")
}

#[test]
fn members_of_an_agent_team_get_no_row_until_the_user_takes_one_over() {
    let app = App::new("headless-team", json!({}));
    let write = |sid: &str, text: String| {
        std::fs::write(transcript_path(&app, sid), text).unwrap();
    };
    let from_lead = |sid: &str| teammate(&app, sid, "team-lead");
    write("member", from_lead("member"));
    write("done", from_lead("done") + &from_lead("done"));
    write("lead", typed(&app, "lead") + &from_lead("lead"));
    write("lead-cleared", teammate(&app, "lead-cleared", "bob"));
    write("taken", from_lead("taken") + &typed(&app, "taken"));
    shows(&app, &["lead", "lead-cleared", "taken"]);
    let args = ["--agent-id", "eve@crew", "--agent-name", "eve"];
    let _live = run_claude(&app, "running", &args, true);
    std::thread::sleep(Duration::from_secs(2));
    shows(&app, &["lead", "lead-cleared", "taken"]);
    let _tui = run_claude(&app, "member", &["--resume", "member"], true);
    shows(&app, &["lead", "lead-cleared", "member", "taken"]);
}

#[test]
fn a_member_the_user_typed_into_keeps_its_row_and_task_however_long_it_works_after() {
    let app = App::new("headless-team-long", json!({}));
    let now = overseer::util::format_rfc3339(overseer::util::now_ms());
    let work = |sid: &str| {
        let mut e: Value = serde_json::from_str(&entry(&app, sid, Some("cli"))).unwrap();
        e["type"] = json!("assistant");
        e["timestamp"] = json!(now);
        e["message"]["content"] = json!("x".repeat(1000));
        format!("{e}\n").repeat(300)
    };
    let write = |sid: &str, text: &str| {
        std::fs::write(transcript_path(&app, sid), text).unwrap();
    };
    let start = |sid: &str| teammate(&app, sid, "team-lead") + &work(sid);
    write("member", &(start("member") + &work("member")));
    write(
        "before",
        &(start("before") + &typed(&app, "before") + &work("before")),
    );
    let mut text = start("watched") + &typed(&app, "watched");
    write("watched", &text);
    shows(&app, &["before", "watched"]);
    wait_until(|| task_lines(&app).len() == 2);
    let ids = || {
        let tasks = app.ok("GET", "/v1/tasks", Value::Null);
        let mut ids: Vec<String> = tasks
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["id"].to_string())
            .collect();
        ids.sort();
        ids
    };
    let tasks = ids();
    text += &work("watched");
    write("watched", &text);
    std::thread::sleep(Duration::from_secs(3));
    shows(&app, &["before", "watched"]);
    assert_eq!(ids(), tasks);
}

fn now(text: &str) -> String {
    let at = overseer::util::format_rfc3339(overseer::util::now_ms());
    text.replace("2026-01-01T10:00:00.000Z", &at)
}

fn extra(app: &App, sid: &str, kind: &str, more: Value) -> String {
    let mut e: Value = serde_json::from_str(&entry(app, sid, Some("cli"))).unwrap();
    e["type"] = json!(kind);
    e.as_object_mut().unwrap().remove("message");
    for (k, v) in more.as_object().unwrap() {
        e[k] = v.clone();
    }
    format!("{e}\n")
}

fn steered(app: &App, sid: &str) -> String {
    let queued = json!({"type": "queued_command", "commandMode": "prompt", "prompt": "steer",
        "origin": {"kind": "human"}});
    extra(app, sid, "attachment", json!({"attachment": queued}))
}

#[test]
fn a_member_with_any_entry_the_team_did_not_write_is_listed() {
    let app = App::new("headless-team-shapes", json!({}));
    let said = |sid: &str, text: &str| {
        extra(
            &app,
            sid,
            "user",
            json!({"message": {"role": "user", "content": text}}),
        )
    };
    let own = |sid: &str| {
        let result = json!([{"type": "tool_result", "tool_use_id": "t", "content": "hi"}]);
        extra(
            &app,
            sid,
            "user",
            json!({"message": {"role": "user", "content": result}}),
        ) + &extra(
            &app,
            sid,
            "attachment",
            json!({"attachment": {"type": "environment"}}),
        ) + &extra(&app, sid, "last-prompt", json!({"leafUuid": "u"}))
            + &extra(&app, sid, "system", json!({"subtype": "turn_duration"}))
            + &teammate(&app, sid, "team-lead")
    };
    for (sid, more) in [
        ("bash", said("bash", "<bash-input>ls</bash-input>")),
        ("new", extra(&app, "new", "brand-new", json!({}))),
        ("own", String::new()),
        (
            "slash",
            said("slash", "<command-name>/model</command-name>"),
        ),
        ("steered", steered(&app, "steered")),
    ] {
        let text = teammate(&app, sid, "team-lead") + &own(sid) + &more + &own(sid);
        std::fs::write(transcript_path(&app, sid), text).unwrap();
    }
    shows(&app, &["bash", "new", "slash", "steered"]);
}

#[test]
fn hiding_a_row_deletes_nothing_and_it_comes_back_as_it_was() {
    let mut app = App::new("headless-hide-back", json!({}));
    let write = |app: &App, sid: &str, text: &str| {
        let title = extra(
            app,
            sid,
            "ai-title",
            json!({"aiTitle": "Build it", "entrypoint": null}),
        );
        std::fs::write(transcript_path(app, sid), now(&(text.to_string() + &title))).unwrap();
    };
    let tasks = |app: &App| app.ok("GET", "/v1/tasks", Value::Null);
    write(&app, "m", &typed(&app, "m"));
    write(&app, "p", &typed(&app, "p"));
    wait_until(|| task_lines(&app).len() == 2);
    let line = line_id(&app, "m");
    let of = |app: &App, line: &str| {
        let all = tasks(app);
        let t = all.as_array().unwrap().iter();
        t.clone().find(|t| t["lineId"] == line).cloned()
    };
    let before = of(&app, &line).unwrap();
    app.kill_daemon();
    let member = teammate(&app, "m", "team-lead");
    write(&app, "m", &member);
    write(&app, "p", &entry(&app, "p", Some("sdk-cli")));
    app.crash_and_restart();
    wait_until(|| sessions(&app).is_empty() && tasks(&app) == json!([]));
    let path = format!("/v1/tasks/{}", before["id"].as_str().unwrap());
    let kept = app.ok("GET", &path, Value::Null);
    let task = if kept["task"].is_object() {
        &kept["task"]
    } else {
        &kept
    };
    assert_eq!(task["number"], before["number"]);
    write(&app, "m", &(member + &steered(&app, "m")));
    shows(&app, &["m"]);
    wait_until(|| of(&app, &line).is_some());
    let after = of(&app, &line).unwrap();
    for k in ["id", "number", "title", "createdAt", "project"] {
        assert_eq!(after[k], before[k], "{k}");
    }
    assert_eq!(line_id(&app, "m"), line);
}

#[test]
fn a_named_row_of_a_deleted_codex_session_goes_on_with_its_sub_agent() {
    let app = App::new("headless-codex-named", json!({}));
    let id = |n: u32| format!("01c00000-0000-7000-8000-{n:012}");
    let (named, first, second, other) = (id(1), id(2), id(3), id(4));
    let root = rollout(&app, &named, "cli");
    let spawn = json!({"subagent": {"thread_spawn": {"parent_thread_id": named}}});
    codex_thread(&app, &first, json!({"source": spawn}));
    codex_thread(&app, &second, json!({"source": spawn}));
    rollout(&app, &other, "cli");
    shows(&app, &[&named, &other]);
    let title = format!("/v1/lines/{}/title", line_id(&app, &named));
    app.ok("PUT", &title, json!({"title": "mine"}));
    std::fs::remove_file(root).unwrap();
    std::thread::sleep(Duration::from_secs(2));
    shows(&app, &[&named, &other]);
    let of = |sid: &str| {
        let all = lines(&app);
        let mut all = all.iter();
        all.find(|l| l["line"]["agentSessionId"] == sid)
            .unwrap()
            .clone()
    };
    let tui = codex_run(&app, &["resume", &first]);
    wait_until(|| of(&named)["local"]["pid"] == tui.0.id());
    assert_eq!(of(&named)["local"]["titleOverride"], "mine");
    let more = codex_run(&app, &["resume", &second]);
    std::thread::sleep(Duration::from_secs(3));
    let pid = &of(&named)["local"]["pid"];
    assert!(*pid == tui.0.id() || *pid == more.0.id());
    assert_eq!(of(&other)["local"]["pid"], Value::Null);
    drop((tui, more));
    std::thread::sleep(Duration::from_secs(2));
    shows(&app, &[&named, &other]);
}

#[test]
fn a_codex_sub_agent_of_a_deleted_session_is_listed_once_the_user_resumes_it() {
    const NEIGHBOUR: &str = "01d00000-0000-7000-8000-000000000001";
    const ORPHAN: &str = "01d00000-0000-7000-8000-000000000002";
    let app = App::new("headless-codex-orphan", json!({}));
    rollout(&app, NEIGHBOUR, "cli");
    let gone = "01a00000-0000-7000-8000-0000000000ff";
    let spawn = json!({"subagent": {"thread_spawn": {"parent_thread_id": gone}}});
    codex_thread(&app, ORPHAN, json!({"source": spawn}));
    shows(&app, &[NEIGHBOUR]);
    let tui = codex_run(&app, &["resume", ORPHAN]);
    let mut both = [ORPHAN, NEIGHBOUR];
    both.sort_unstable();
    shows(&app, &both);
    let pid = json!(tui.0.id());
    wait_until(|| {
        lines(&app)
            .iter()
            .any(|l| l["line"]["agentSessionId"] == ORPHAN && l["local"]["pid"] == pid)
    });
    drop(tui);
    std::thread::sleep(Duration::from_secs(2));
    shows(&app, &both);
}

#[test]
fn a_terminal_session_opened_from_an_agents_shell_stays_listed() {
    let app = App::new("headless-nested", json!({}));
    let mut e: Value = serde_json::from_str(&entry(&app, "nested", Some("cli"))).unwrap();
    e["nestedSession"] = json!(true);
    std::fs::write(transcript_path(&app, "nested"), format!("{e}\n")).unwrap();
    shows(&app, &["nested"]);
}
