mod common;

use common::{bin, read_until, send, strs, wait, wait_for, App};
use serde_json::{json, Value};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn message(id: &str, role: &str, text: &str) -> Value {
    json!({"type": "message", "id": id, "sessionId": "s", "turnId": "t1", "createdAt": 1_700_000_000_000i64,
        "updatedAt": 1_700_000_000_000i64, "generationStatus": "completed", "role": role,
        "content": [{"type": "text", "text": text}], "source": "user"})
}

fn store(home: &Path, sid: &str, cwd: &str, entries: &[Value]) -> PathBuf {
    let dir = home.join(".vibe/logs/session/unified").join(sid);
    let g = dir.join("generations/0000000000000001");
    for d in [&g, &dir.join("chunks"), &dir.join("journal")] {
        std::fs::create_dir_all(d).unwrap();
    }
    let digest = "a".repeat(64);
    std::fs::write(
        dir.join(format!("chunks/{digest}.json")),
        json!(entries).to_string(),
    )
    .unwrap();
    std::fs::write(
        g.join("projection-state.json"),
        json!({"projection_state_version": 1, "session_id": sid, "snapshot_sequence": 0, "watermark": 0,
            "snapshot": {"history": {"entries": []}}})
        .to_string(),
    )
    .unwrap();
    std::fs::write(
        g.join("runtime-state.json"),
        json!({"runtime_state_version": 3, "session_id": sid, "identity": {"kind": "root"}})
            .to_string(),
    )
    .unwrap();
    std::fs::write(
        g.join("manifest.json"),
        json!({"manifest_version": 1, "session_id": sid, "generation": "0000000000000001",
            "snapshot_sequence": 0, "execution_state": "quiescent",
            "runtime_state": {"path": "runtime-state.json", "sha256": "0".repeat(64)},
            "projection_state": {"path": "projection-state.json", "sha256": "0".repeat(64), "chunks": [digest]},
            "recovery_journal_segment": {"path": "journal/0000000000000001.jsonl", "first_sequence": 1}})
        .to_string(),
    )
    .unwrap();
    std::fs::write(dir.join("journal/0000000000000001.jsonl"), "").unwrap();
    std::fs::write(
        dir.join("CURRENT"),
        format!(
            "{}\n",
            json!({"store_format": "mistral.vibe.unified-session-store/v1", "store_format_minor": 10,
                "session_id": sid, "generation": "0000000000000001", "snapshot_sequence": 0,
                "manifest_sha256": "0".repeat(64)})
        ),
    )
    .unwrap();
    let meta = json!({"session_id": sid, "parent_session_id": null, "start_time": "2026-11-11T10:00:00+00:00",
        "end_time": "2026-11-11T10:05:00+00:00", "git_commit": null, "git_branch": null,
        "environment": {"working_directory": cwd}, "origin_directory": cwd, "username": "u",
        "child_sessions": [], "loops": [], "title": "Fix the login bug", "title_source": "auto",
        "archived_at": null, "config": {"active_model": "mistral-medium-3.5", "model_name": "mistral-medium-latest"}});
    std::fs::write(
        dir.join("meta.json"),
        serde_json::to_string_pretty(&meta).unwrap(),
    )
    .unwrap();
    dir
}

fn hook(app: &App, event: &str, pid: u64, stdin: Value) {
    let mut c = Command::new(bin());
    app.fx.env(&mut c);
    let mut child = c
        .args(["hook", "vibe", event, &pid.to_string()])
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(stdin.to_string().as_bytes())
        .unwrap();
    assert!(child.wait().unwrap().success());
}

fn vibe_line(app: &App, sid: &str) -> Option<Value> {
    app.ok("GET", "/v1/lines?all=true", Value::Null)
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["line"]["agent"] == "vibe" && l["line"]["agentSessionId"] == sid)
        .cloned()
}

#[test]
fn a_running_vibe_session_is_a_line_with_chat_and_hook_state() {
    let app = App::new("vibe-line", json!({}));
    let wt = app.fx.wt.to_string_lossy().into_owned();
    let home = app.fx.base.join("home");
    let sid = "2aea6685-2327-ee7a-3ac1-0a194fdd8de9";
    let agents = app.ok("GET", "/v1/agents", Value::Null);
    let a = agents
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["id"] == "vibe")
        .unwrap();
    assert_eq!(a["name"], "Mistral Vibe");
    assert_eq!(a["installed"], true);
    assert_eq!(a["sessions"], true);
    assert_eq!(a["models"], json!([]));

    let t = app.ok("POST", "/v1/terms", json!({"cwd": wt, "agent": "vibe"}));
    assert_eq!(strs(&t["cmd"]), ["vibe", "--auto-approve"]);
    let tid = t["id"].as_str().unwrap().to_string();
    let pid = wait_for(|| {
        app.ok("GET", &format!("/v1/terms/{tid}"), Value::Null)["pid"]
            .as_u64()
            .filter(|p| *p > 0)
    });
    let dir = store(
        &home,
        sid,
        &wt,
        &[
            message("m1", "user", "Fix the login bug"),
            message("m2", "assistant", "On it."),
        ],
    );
    let active = home.join(".vibe/logs/session/active");
    std::fs::create_dir_all(&active).unwrap();
    std::fs::write(
        active.join(format!("{sid}.lock.json")),
        json!({"lease_version": 1, "session_id": sid, "process_id": pid}).to_string(),
    )
    .unwrap();

    let l = wait_for(|| vibe_line(&app, sid).filter(|l| l["local"]["termId"] == tid.as_str()));
    let line = l["line"]["id"].as_str().unwrap().to_string();
    assert_eq!(l["local"]["title"], "Fix the login bug");
    assert_eq!(
        l["local"]["resumeCommand"].as_str().unwrap(),
        format!("cd {wt} && vibe --auto-approve --resume {sid}")
    );

    let chat = app.ok("GET", &format!("/v1/lines/{line}/chat"), Value::Null);
    assert_eq!(chat["model"], "mistral-medium-3.5");
    let e = chat["entries"].as_array().unwrap();
    assert_eq!(e.len(), 2);
    assert_eq!(e[0]["kind"], "user");
    assert_eq!(e[1]["text"], "On it.");
    let cursor = chat["cursor"].as_u64().unwrap();

    let base = json!({"session_id": sid, "parent_session_id": null, "cwd": wt,
        "transcript_path": dir.to_string_lossy()});
    let with = |name: &str, extra: Value| {
        let mut v = base.clone();
        v["hook_event_name"] = json!(name);
        for (k, x) in extra.as_object().unwrap() {
            v[k] = x.clone();
        }
        v
    };
    hook(
        &app,
        "pre_agent",
        pid,
        with(
            "pre_agent",
            json!({"agent_name": "default", "turn_id": "t2", "prompt": "go"}),
        ),
    );
    wait(|| vibe_line(&app, sid).is_some_and(|l| l["local"]["busy"] == true));
    hook(
        &app,
        "notification",
        pid,
        with(
            "notification",
            json!({"notification_type": "approval_requested", "message": "m", "tool_name": "file_system.bash"}),
        ),
    );
    wait(|| vibe_line(&app, sid).is_some_and(|l| l["local"]["needsInput"] == true));

    let mut events = std::os::unix::net::UnixStream::connect(&app.fx.sock).unwrap();
    events
        .set_read_timeout(Some(std::time::Duration::from_millis(200)))
        .unwrap();
    events
        .write_all(b"GET /v1/events HTTP/1.1\r\nHost: unix\r\n\r\n")
        .unwrap();
    let rec = json!({"recovery_journal_record_version": 1, "sequence": 1, "previous_record_sha256": null,
        "record_sha256": "0".repeat(64), "type": "projection_delta",
        "payload": {"watermark": 1, "delta": [{"op": "append_entry", "entry": message("m3", "assistant", "Done.")}]}});
    std::fs::OpenOptions::new()
        .append(true)
        .open(dir.join("journal/0000000000000001.jsonl"))
        .unwrap()
        .write_all(format!("{rec}\n").as_bytes())
        .unwrap();
    let want = format!("\"lineId\":\"{line}\"");
    let mut buf = String::new();
    let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let seen = |buf: &str, ev: &str| {
        buf.split("\n\n")
            .any(|e| e.contains(&format!("event: {ev}")) && e.contains(&want))
    };
    while !seen(&buf, "line.chat") || !seen(&buf, "line.activity") {
        assert!(std::time::Instant::now() < end, "{buf}");
        let mut b = [0u8; 4096];
        if let Ok(n) = std::io::Read::read(&mut events, &mut b) {
            buf.push_str(&String::from_utf8_lossy(&b[..n]));
        }
    }
    let more = wait_for(|| {
        let c = app.ok(
            "GET",
            &format!("/v1/lines/{line}/chat?after={cursor}"),
            Value::Null,
        );
        (c["entries"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["id"] == "m3"))
        .then_some(c)
    });
    assert_eq!(more["reset"], false);

    hook(
        &app,
        "post_agent",
        pid,
        with("post_agent", json!({"agent_name": "default"})),
    );
    wait(|| {
        vibe_line(&app, sid)
            .is_some_and(|l| l["local"]["busy"] == false && l["local"]["needsInput"] == false)
    });
    let act = app.ok("GET", &format!("/v1/lines/{line}/activity"), Value::Null);
    assert_eq!(act["transcript"], true);
    assert_eq!(act["lastAssistantText"], "Done.");
}

#[test]
fn a_vibe_task_in_a_project_nobody_trusted_leaves_the_question_to_vibe() {
    let app = App::new("vibe-untrusted", json!({}));
    let wt = app.fx.wt.to_string_lossy().into_owned();
    let t = app.ok(
        "POST",
        "/v1/tasks",
        json!({"title": "Fix it", "project": wt, "agent": "vibe"}),
    );
    let s = app.ok(
        "POST",
        &format!("/v1/tasks/{}/start", t["id"].as_str().unwrap()),
        json!({}),
    );
    let term = app.ok(
        "GET",
        &format!("/v1/terms/{}", s["termId"].as_str().unwrap()),
        Value::Null,
    );
    let cmd = strs(&term["cmd"]);
    assert!(!cmd.contains(&"--trust".to_string()), "{cmd:?}");
    assert_eq!(cmd[cmd.len() - 2..], ["--", "<prompt>"]);
}

#[test]
fn a_vibe_task_in_a_trusted_project_starts_trusted_and_moves_to_review_when_its_turn_ends() {
    let app = App::new("vibe-task", json!({}));
    let wt = app.fx.wt.to_string_lossy().into_owned();
    let vibe = app.fx.base.join("home/.vibe");
    std::fs::create_dir_all(&vibe).unwrap();
    std::fs::write(
        vibe.join("trusted_folders.toml"),
        format!(
            "trusted = [\n    \"{}\",\n]\nuntrusted = []\n",
            app.fx.base.canonicalize().unwrap().display()
        ),
    )
    .unwrap();
    let t = app.ok(
        "POST",
        "/v1/tasks",
        json!({"title": "Fix it", "description": "now", "project": wt, "agent": "vibe"}),
    );
    let id = t["id"].as_str().unwrap().to_string();
    let s = app.ok("POST", &format!("/v1/tasks/{id}/start"), json!({}));
    let term = app.ok(
        "GET",
        &format!("/v1/terms/{}", s["termId"].as_str().unwrap()),
        Value::Null,
    );
    let cmd = strs(&term["cmd"]);
    assert_eq!(cmd[0], "vibe");
    assert!(cmd.contains(&"--trust".to_string()), "{cmd:?}");
    assert!(cmd.contains(&"--auto-approve".to_string()), "{cmd:?}");
    assert_eq!(cmd[cmd.len() - 2..], ["--", "<prompt>"]);
    let log = || std::fs::read_to_string(app.fx.base.join("stub.log")).unwrap_or_default();
    wait(|| log().contains("-- Fix it"));
    assert!(log().contains("vibe --trust"), "{}", log());

    let wt_dir = s["worktreePath"]
        .as_str()
        .map(str::to_string)
        .unwrap_or_else(|| app.task(&id)["worktreePath"].as_str().unwrap().to_string());
    let pid = term["pid"].as_u64().unwrap();
    let sid = "6c1f2e3d-4a5b-4c6d-9e7f-8091a2b3c4d5";
    let home = app.fx.base.join("home");
    store(&home, sid, &wt_dir, &[message("m1", "user", "Fix it")]);
    let active = home.join(".vibe/logs/session/active");
    std::fs::create_dir_all(&active).unwrap();
    std::fs::write(
        active.join(format!("{sid}.lock.json")),
        json!({"lease_version": 1, "session_id": sid, "process_id": pid}).to_string(),
    )
    .unwrap();
    let l = wait_for(|| vibe_line(&app, sid).filter(|l| l["local"]["termId"] == term["id"]));
    let resume = l["local"]["resumeCommand"].as_str().unwrap();
    assert!(
        resume.ends_with(&format!("vibe --trust --auto-approve --resume {sid}")),
        "{resume}"
    );
    assert!(
        !resume.contains(" -- ") && !resume.contains("Fix it"),
        "{resume}"
    );
    let body = |event: &str| {
        json!({"session_id": sid, "parent_session_id": null, "cwd": wt_dir, "transcript_path": "",
            "hook_event_name": event, "agent_name": "default"})
    };
    hook(&app, "pre_agent", pid, body("pre_agent"));
    wait(|| vibe_line(&app, sid).is_some_and(|l| l["local"]["busy"] == true));
    hook(&app, "post_agent", pid, body("post_agent"));
    wait(|| app.task(&id)["status"] == "in_testing");
}

#[test]
fn an_ended_vibe_session_stops_being_mid_turn_even_when_no_hook_fires() {
    let app = App::new("vibe-ended", json!({}));
    let wt = app.fx.wt.to_string_lossy().into_owned();
    let sid = "9d2c3b4a-5e6f-4a7b-8c9d-0e1f2a3b4c5d";
    let home = app.fx.base.join("home");
    store(&home, sid, &wt, &[message("m1", "user", "hi")]);
    let t = app.ok(
        "POST",
        "/v1/terms",
        json!({"cwd": wt, "cmd": ["vibe", "--resume", sid]}),
    );
    let tid = t["id"].as_str().unwrap().to_string();
    let pid = wait_for(|| {
        app.ok("GET", &format!("/v1/terms/{tid}"), Value::Null)["pid"]
            .as_u64()
            .filter(|p| *p > 0)
    });
    let l = wait_for(|| vibe_line(&app, sid).filter(|l| l["local"]["termId"] == tid.as_str()));
    let line = l["line"]["id"].as_str().unwrap().to_string();

    let active = home.join(".vibe/logs/session/active");
    std::fs::create_dir_all(&active).unwrap();
    let lock = active.join(format!("{sid}.lock.json"));
    std::fs::write(
        &lock,
        json!({"lease_version": 1, "session_id": sid, "process_id": pid}).to_string(),
    )
    .unwrap();
    hook(
        &app,
        "pre_agent",
        pid,
        json!({"session_id": sid, "parent_session_id": null, "cwd": wt, "transcript_path": "",
            "hook_event_name": "pre_agent", "agent_name": "default", "turn_id": "t1", "prompt": "go"}),
    );
    wait(|| vibe_line(&app, sid).is_some_and(|l| l["local"]["busy"] == true));
    let (code, plan) = app.req("POST", &format!("/v1/lines/{line}/close"), Value::Null);
    assert_eq!(code, 409, "{plan}");
    assert_eq!(plan["predicates"]["atPrompt"]["ok"], false, "{plan}");

    std::fs::remove_file(&lock).unwrap();
    wait(|| vibe_line(&app, sid).is_some_and(|l| l["local"]["busy"] == false));
    let (_, plan) = app.req("POST", &format!("/v1/lines/{line}/close"), Value::Null);
    assert_eq!(plan["predicates"]["alive"]["ok"], true, "{plan}");
    assert_eq!(plan["predicates"]["atPrompt"]["ok"], true, "{plan}");
}

#[test]
fn a_resumed_vibe_term_without_a_lease_keeps_its_line() {
    let app = App::new("vibe-resume", json!({}));
    let wt = app.fx.wt.to_string_lossy().into_owned();
    let sid = "5b0e1d2c-3f4a-4b5c-8d6e-7f8091a2b3c4";
    store(
        &app.fx.base.join("home"),
        sid,
        &wt,
        &[message("m1", "user", "Resume me")],
    );
    let t = app.ok(
        "POST",
        "/v1/terms",
        json!({"cwd": wt, "cmd": ["vibe", "--resume", sid]}),
    );
    let tid = t["id"].as_str().unwrap().to_string();
    let l = wait_for(|| vibe_line(&app, sid).filter(|l| l["local"]["termId"] == tid.as_str()));
    assert_eq!(l["line"]["state"], "active");
    assert_eq!(
        l["local"]["resumeCommand"].as_str().unwrap(),
        format!("cd {wt} && vibe --resume {sid}")
    );
}

fn envelope(status: &str, completed: Option<i64>) -> String {
    let mut turn = json!({"id": "turn-1", "queueItemId": "q1", "startedAt": 1_795_077_719_099i64,
        "status": status});
    if let Some(c) = completed {
        turn["completedAt"] = json!(c);
    }
    format!(
        "{}\n",
        json!({"payload": {"delta": [{"op": "set_envelope", "state": {"activeCallbacks": [],
            "history": {"entries": []}, "latestTurn": turn, "session": {"id": "s"}}}]},
            "sequence": 7, "type": "projection_delta"})
    )
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

#[test]
fn a_vibe_turn_the_store_says_is_over_stops_being_mid_turn_while_the_session_stays_open() {
    let app = App::new("vibe-turn-over", json!({}));
    let wt = app.fx.wt.to_string_lossy().into_owned();
    let sid = "6b1f0c2e-3d4a-4b5c-8d6e-7f8091a2b3c4";
    let home = app.fx.base.join("home");
    let dir = store(&home, sid, &wt, &[message("m1", "user", "hi")]);
    let journal = dir.join("journal/0000000000000001.jsonl");
    let t = app.ok(
        "POST",
        "/v1/terms",
        json!({"cwd": wt, "cmd": ["vibe", "--resume", sid]}),
    );
    let tid = t["id"].as_str().unwrap().to_string();
    let pid = wait_for(|| {
        app.ok("GET", &format!("/v1/terms/{tid}"), Value::Null)["pid"]
            .as_u64()
            .filter(|p| *p > 0)
    });
    let active = home.join(".vibe/logs/session/active");
    std::fs::create_dir_all(&active).unwrap();
    std::fs::write(
        active.join(format!("{sid}.lock.json")),
        json!({"lease_version": 1, "session_id": sid, "process_id": pid}).to_string(),
    )
    .unwrap();
    let l = wait_for(|| vibe_line(&app, sid).filter(|l| l["local"]["termId"] == tid.as_str()));
    let line = l["line"]["id"].as_str().unwrap().to_string();
    let pre_agent = || {
        hook(
            &app,
            "pre_agent",
            pid,
            json!({"session_id": sid, "parent_session_id": null, "cwd": wt, "transcript_path": "",
                "hook_event_name": "pre_agent", "agent_name": "default", "turn_id": "t1", "prompt": "go"}),
        )
    };

    std::fs::write(&journal, envelope("in_progress", None)).unwrap();
    pre_agent();
    wait(|| vibe_line(&app, sid).is_some_and(|l| l["local"]["busy"] == true));
    let (code, _) = app.req("POST", &format!("/v1/lines/{line}/close"), Value::Null);
    assert_eq!(code, 409);

    std::thread::sleep(std::time::Duration::from_millis(50));
    std::fs::write(&journal, envelope("completed", Some(now_ms()))).unwrap();
    wait(|| vibe_line(&app, sid).is_some_and(|l| l["local"]["busy"] == false));
    let (_, plan) = app.req("POST", &format!("/v1/lines/{line}/close"), Value::Null);
    assert_eq!(plan["predicates"]["alive"]["ok"], true, "{plan}");
    assert_eq!(plan["predicates"]["atPrompt"]["ok"], true, "{plan}");

    std::thread::sleep(std::time::Duration::from_millis(50));
    pre_agent();
    wait(|| vibe_line(&app, sid).is_some_and(|l| l["local"]["busy"] == true));
}

#[test]
fn chat_mode_reaches_an_idle_vibe_line_despite_its_terminal_redrawing() {
    let app = App::new("vibe-bcast", json!({}));
    let wt = app.fx.wt.to_string_lossy().into_owned();
    let home = app.fx.base.join("home");
    let sid = "7d2a1b0c-9e8f-4a7b-8c5d-1e2f3a4b5c6d";
    let t = app.ok("POST", "/v1/terms", json!({"cwd": wt, "agent": "vibe"}));
    let tid = t["id"].as_str().unwrap().to_string();
    let pid = wait_for(|| {
        app.ok("GET", &format!("/v1/terms/{tid}"), Value::Null)["pid"]
            .as_u64()
            .filter(|p| *p > 0)
    });
    store(&home, sid, &wt, &[message("m1", "user", "hi")]);
    let active = home.join(".vibe/logs/session/active");
    std::fs::create_dir_all(&active).unwrap();
    std::fs::write(
        active.join(format!("{sid}.lock.json")),
        json!({"lease_version": 1, "session_id": sid, "process_id": pid}).to_string(),
    )
    .unwrap();
    let l = wait_for(|| vibe_line(&app, sid).filter(|l| l["local"]["termId"] == tid.as_str()));
    let line = l["line"]["id"].as_str().unwrap().to_string();

    let base = json!({"session_id": sid, "parent_session_id": null, "cwd": wt,
        "transcript_path": "", "agent_name": "default"});
    let with = |name: &str| {
        let mut v = base.clone();
        v["hook_event_name"] = json!(name);
        v
    };
    hook(&app, "pre_agent", pid, with("pre_agent"));
    wait(|| vibe_line(&app, sid).is_some_and(|l| l["local"]["busy"] == true));
    hook(&app, "post_agent", pid, with("post_agent"));
    wait(|| vibe_line(&app, sid).is_some_and(|l| l["local"]["busy"] == false));

    let mut ws = app.ws(&tid);
    read_until(&mut ws, "> ");
    send(&mut ws, "x\r");
    read_until(&mut ws, "got: x");

    let r = app.ok(
        "POST",
        "/v1/broadcast",
        json!({"text": "hello from chat mode", "lineIds": [line], "onlyIdle": true, "queue": false}),
    );
    assert_eq!(r["results"][0]["result"], "sent", "{r}");
    read_until(&mut ws, "got: hello from chat mode");
}

#[test]
fn a_vibe_session_is_a_line_from_its_lease_before_its_first_prompt_saves_a_store() {
    let app = App::new("vibe-pending", json!({}));
    let wt = app.fx.wt.to_string_lossy().into_owned();
    let home = app.fx.base.join("home");
    let sid = "3c4d5e6f-7a8b-4c9d-8e0f-1a2b3c4d5e6f";
    let t = app.ok("POST", "/v1/terms", json!({"cwd": wt, "agent": "vibe"}));
    let tid = t["id"].as_str().unwrap().to_string();
    let pid = wait_for(|| {
        app.ok("GET", &format!("/v1/terms/{tid}"), Value::Null)["pid"]
            .as_u64()
            .filter(|p| *p > 0)
    });
    let active = home.join(".vibe/logs/session/active");
    std::fs::create_dir_all(&active).unwrap();
    let lock = active.join(format!("{sid}.lock.json"));
    std::fs::write(
        &lock,
        json!({"acquired_at": "2026-11-11T10:00:00.000Z", "lease_version": 1,
            "process_id": pid, "session_id": sid})
        .to_string(),
    )
    .unwrap();

    let l = wait_for(|| vibe_line(&app, sid).filter(|l| l["local"]["termId"] == tid.as_str()));
    let line = l["line"]["id"].as_str().unwrap().to_string();
    assert_eq!(l["local"]["pid"], pid, "{l}");
    assert_eq!(l["local"]["cwd"], wt, "{l}");

    store(
        &home,
        sid,
        &wt,
        &[message("m1", "user", "Fix the login bug")],
    );
    let l =
        wait_for(|| vibe_line(&app, sid).filter(|l| l["local"]["title"] == "Fix the login bug"));
    assert_eq!(l["line"]["id"], line.as_str());
    assert_eq!(l["local"]["termId"], tid.as_str());
}

fn wait_busy(app: &App, sid: &str, tid: &str, busy: bool) {
    assert!(
        busy_within(app, sid, tid, busy, 20),
        "busy never became {busy}\nline: {:?}",
        vibe_line(app, sid)
    );
}

fn busy_within(app: &App, sid: &str, tid: &str, busy: bool, secs: u64) -> bool {
    let end = std::time::Instant::now() + std::time::Duration::from_secs(secs);
    while std::time::Instant::now() < end {
        let line = vibe_line(app, sid);
        if line
            .as_ref()
            .is_some_and(|l| l["local"]["termId"] == tid && l["local"]["busy"] == busy)
        {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    false
}

fn signal_children(pid: u64, sig: &str) {
    Command::new("pkill")
        .args([sig, "-P", &pid.to_string()])
        .status()
        .unwrap();
}

#[test]
fn a_busy_terminal_detector_is_cleared_once_the_store_says_the_turn_is_over() {
    let app = App::new("vibe-detector", json!({}));
    let wt = app.fx.wt.to_string_lossy().into_owned();
    let home = app.fx.base.join("home");
    let sid = "8e3b2c1d-0f9a-4b8c-9d7e-2f3a4b5c6d7e";
    let dir = store(&home, sid, &wt, &[message("m1", "user", "hi")]);
    let journal = dir.join("journal/0000000000000001.jsonl");
    std::fs::write(&journal, envelope("running", None)).unwrap();
    let t = app.ok("POST", "/v1/terms", json!({"cwd": wt, "agent": "vibe"}));
    let tid = t["id"].as_str().unwrap().to_string();
    let pid = wait_for(|| {
        app.ok("GET", &format!("/v1/terms/{tid}"), Value::Null)["pid"]
            .as_u64()
            .filter(|p| *p > 0)
    });
    let active = home.join(".vibe/logs/session/active");
    std::fs::create_dir_all(&active).unwrap();
    std::fs::write(
        active.join(format!("{sid}.lock.json")),
        json!({"lease_version": 1, "session_id": sid, "process_id": pid}).to_string(),
    )
    .unwrap();
    wait_for(|| vibe_line(&app, sid).filter(|l| l["local"]["termId"] == tid.as_str()));
    hook(
        &app,
        "session_start",
        pid,
        json!({"session_id": sid, "parent_session_id": null, "cwd": wt, "transcript_path": "",
            "hook_event_name": "session_start"}),
    );
    let mut ws = app.ws(&tid);
    read_until(&mut ws, "> ");
    send(&mut ws, "spin\r");
    std::thread::sleep(std::time::Duration::from_millis(300));
    signal_children(pid, "-STOP");
    std::thread::sleep(std::time::Duration::from_millis(4600));
    signal_children(pid, "-CONT");
    let mut seen = false;
    for _ in 0..3 {
        send(&mut ws, "spin\r");
        seen = busy_within(&app, sid, &tid, true, 8);
        if seen {
            break;
        }
    }
    assert!(
        seen,
        "busy never became true\nline: {:?}",
        vibe_line(&app, sid)
    );
    std::fs::OpenOptions::new()
        .append(true)
        .open(&journal)
        .unwrap()
        .write_all(envelope("completed", Some(now_ms())).as_bytes())
        .unwrap();
    wait_busy(&app, sid, &tid, false);
}
