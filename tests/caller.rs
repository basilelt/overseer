#![cfg(unix)]

mod common;

use common::{bin, git, read_until, send, version, wait, wait_for, App};
use serde_json::{json, Value};

struct Agent<'a> {
    app: &'a App,
    task: String,
    term: String,
}

fn id(v: &Value) -> String {
    v["id"].as_str().unwrap().to_string()
}

fn agent<'a>(app: &'a App, title: &str) -> Agent<'a> {
    let wt = app.fx.wt.to_string_lossy();
    let body = json!({"title": title, "project": wt, "agent": "claude"});
    let task = id(&app.ok("POST", "/v1/tasks", body));
    let t = app.ok("POST", &format!("/v1/tasks/{task}/start"), json!({}));
    let term = t["termId"].as_str().unwrap().to_string();
    let mut ws = app.ws(&term);
    read_until(&mut ws, "got: ");
    Agent { app, task, term }
}

fn run_in(app: &App, term: &str, lead: &str, script: &str) -> String {
    let n = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let base = app.fx.base.join(format!("run-{n}"));
    let (sh, out, done) = (
        base.with_extension("sh"),
        base.with_extension("out"),
        base.with_extension("done"),
    );
    let text = format!("{script}\n");
    std::fs::write(&sh, text).unwrap();
    let mut ws = app.ws(term);
    let line = format!(
        "{lead}sh {} > {} 2>&1; mv {1} {}\r",
        sh.display(),
        out.display(),
        done.display()
    );
    send(&mut ws, &line);
    wait(|| done.exists());
    std::fs::read_to_string(done).unwrap()
}

fn curl(app: &App, method: &str, target: &str, body: &str) -> String {
    format!(
        "curl -s -m 10 -w '\\n%{{http_code}}' --unix-socket '{}' -X {method} -H 'Content-Type: application/json' --data-raw '{body}' 'http://d{target}'",
        app.fx.sock.display()
    )
}

fn answer(out: &str) -> (u16, Value) {
    let (body, code) = out.trim().rsplit_once('\n').unwrap_or(("", out.trim()));
    (
        code.parse().unwrap_or_else(|_| panic!("{out}")),
        serde_json::from_str(body).unwrap_or(Value::Null),
    )
}

impl Agent<'_> {
    fn sends(&self, method: &str, target: &str, body: Value) -> (u16, Value) {
        let script = curl(self.app, method, target, &body.to_string());
        answer(&run_in(self.app, &self.term, "run ", &script))
    }
}

fn is_refused(r: (u16, Value), what: &str) {
    assert_eq!(r.0, 403, "{what}: {}", r.1);
    let e = r.1["error"].as_str().unwrap_or_default();
    assert!(e.contains("Do not retry"), "{what}: {e}");
}

#[test]
fn an_agent_uses_its_own_task_and_leaves_the_rest_to_the_user() {
    let app = App::new("caller", json!({"autoConcurrency": 0}));
    let a = agent(&app, "Mine");
    let wt = app.fx.wt.to_string_lossy().into_owned();
    let other = id(&app.ok(
        "POST",
        "/v1/tasks",
        json!({"title": "Other", "project": wt}),
    ));

    for (m, t, b) in [
        (
            "POST",
            "/v1/terms".into(),
            json!({"cwd": wt, "cmd": ["/bin/sh"]}),
        ),
        ("GET", format!("/v1/terms/{}/io", a.term), Value::Null),
        (
            "PUT",
            "/v1/tasks/agent-tasks".into(),
            json!({"enabled": false}),
        ),
        (
            "POST",
            format!("/v1/tasks/{}/review", a.task),
            json!({"action": "approve"}),
        ),
        (
            "POST",
            "/v1/upgrade".into(),
            json!({"path": bin(), "force": true}),
        ),
        (
            "POST",
            format!("/v1/tasks/{other}/votes"),
            json!({"from": other, "approve": true, "reason": "ok"}),
        ),
        (
            "POST",
            format!("/v1/tasks/{other}/messages"),
            json!({"from": other, "body": "hi"}),
        ),
        (
            "PATCH",
            format!("/v1/tasks/{other}"),
            json!({"urgent": true}),
        ),
    ] {
        is_refused(a.sends(m, &t, b), &format!("{m} {t}"));
    }

    let (code, v) = a.sends(
        "POST",
        &format!("/v1/tasks/{other}/messages"),
        json!({"body": "hi"}),
    );
    assert_eq!(code, 201, "{v}");
    let got = app.ok("GET", &format!("/v1/tasks/{other}/messages"), Value::Null);
    assert_eq!(got[0]["from"], a.task.as_str(), "{got}");

    let (code, v) = a.sends(
        "POST",
        "/v1/tasks",
        json!({"title": "Found", "project": wt}),
    );
    assert_eq!(code, 201, "{v}");
    assert_eq!(
        (v["origin"].as_str(), v["parentId"].as_str()),
        (Some("agent"), Some(a.task.as_str()))
    );

    let tool = format!(
        "'{}' tool set_task_status '{{\"status\": \"in_testing\"}}'; echo \"exit $?\"",
        bin()
    );
    let out = run_in(&app, &a.term, "run ", &tool);
    assert!(out.contains("exit 0"), "{out}");
    wait(|| app.task(&a.task)["status"] == "in_testing");
}

#[test]
fn a_process_the_agent_left_behind_is_still_the_agent() {
    let app = App::new("caller-bg", json!({"autoConcurrency": 0}));
    let a = agent(&app, "Mine");
    let base = app.fx.base.join("late");
    let ask = curl(
        &app,
        "PUT",
        "/v1/tasks/agent-tasks",
        r#"{"enabled": false}"#,
    );
    let script = format!(
        "(sleep 1; {ask} > {0}; mv {0} {0}.done) > /dev/null 2>&1 &",
        base.display()
    );
    run_in(&app, &a.term, "run ", &script);
    let done = base.with_extension("done");
    wait(|| done.exists());
    is_refused(
        answer(&std::fs::read_to_string(done).unwrap()),
        "background",
    );
}

#[test]
fn the_user_and_their_own_terminals_are_not_limited() {
    let app = App::new("caller-user", json!({"autoConcurrency": 0}));
    let _a = agent(&app, "Mine");
    let wt = app.fx.wt.to_string_lossy().into_owned();
    let term = id(&app.ok(
        "POST",
        "/v1/terms",
        json!({"cwd": wt, "cmd": ["/bin/sh"], "cols": 200, "rows": 24}),
    ));
    let ask = curl(
        &app,
        "PUT",
        "/v1/tasks/agent-tasks",
        r#"{"enabled": false}"#,
    );
    assert_eq!(answer(&run_in(&app, &term, "", &ask)).0, 200);
    let (code, v) = app.req("PUT", "/v1/tasks/agent-tasks", json!({"enabled": true}));
    assert_eq!(code, 200, "{v}");
}

#[test]
fn a_running_agent_keeps_its_tools_and_its_limits_across_a_hot_upgrade() {
    let app = App::new("caller-up", json!({"autoConcurrency": 0}));
    let a = agent(&app, "Mine");
    app.ok("POST", "/v1/upgrade", json!({"path": bin(), "force": true}));
    wait_for(|| version(&app.fx.sock).filter(|v| v["epoch"] == 1));
    is_refused(
        a.sends("PUT", "/v1/tasks/agent-tasks", json!({"enabled": false})),
        "after the upgrade",
    );
    let (code, v) = a.sends(
        "PATCH",
        &format!("/v1/tasks/{}", a.task),
        json!({"progress": {"done": 1, "total": 2}}),
    );
    assert_eq!(code, 200, "{v}");
}

const OFF: &str = r#"{"enabled": false}"#;

fn quietly(ask: &str) -> String {
    format!("unset OVERSEER_TASK_ID; {ask}")
}

fn resumed(app: &App, line: &str) -> String {
    let v = wait_for(|| {
        let (code, v) = app.req(
            "POST",
            &format!("/v1/lines/{line}/resume"),
            json!({"target": "term", "cols": 200, "rows": 30}),
        );
        (code == 201).then_some(v)
    });
    let term = id(&v);
    read_until(&mut app.ws(&term), "❯");
    term
}

#[test]
fn an_agent_resumed_by_hand_is_still_its_task_and_the_shell_it_leaves_is_the_user() {
    let mut app = App::new("caller-hand", json!({"autoConcurrency": 0}));
    let ask = quietly(&curl(&app, "PUT", "/v1/tasks/agent-tasks", OFF));
    let (task, term) = {
        let a = agent(&app, "Mine");
        (a.task.clone(), a.term.clone())
    };
    let line = wait_for(|| app.task(&task)["lineId"].as_str().map(String::from));
    let mut ws = app.ws(&term);
    send(&mut ws, "busy\r");
    app.ok(
        "POST",
        &format!("/v1/terms/{term}/kill"),
        json!({"confirm": true}),
    );
    let term = resumed(&app, &line);
    is_refused(answer(&run_in(&app, &term, "run ", &ask)), "resumed");

    app.crash_and_restart();
    wait(|| app.req("GET", &format!("/v1/terms/{term}"), Value::Null).1["exited"] == json!(false));
    read_until(&mut app.ws(&term), "❯");
    is_refused(answer(&run_in(&app, &term, "run ", &ask)), "restored");

    let mut ws = app.ws(&term);
    send(&mut ws, "\x04");
    read_until(&mut ws, "resume with:");
    let ask = curl(&app, "PUT", "/v1/tasks/agent-tasks", OFF);
    assert_eq!(answer(&run_in(&app, &term, "", &ask)).0, 200);
}

#[cfg(target_os = "linux")]
#[test]
fn a_program_the_agent_detached_is_still_the_agent() {
    let app = App::new("caller-detach", json!({"autoConcurrency": 0}));
    let a = agent(&app, "Mine");
    let base = app.fx.base.join("late");
    let ask = curl(&app, "PUT", "/v1/tasks/agent-tasks", OFF);
    let late = app.fx.base.join("late.sh");
    let text = format!("sleep 1; {ask} > {0}; mv {0} {0}.done\n", base.display());
    std::fs::write(&late, text).unwrap();
    let script = format!("setsid sh {} > /dev/null 2>&1 &", late.display());
    run_in(&app, &a.term, "run ", &script);
    let done = base.with_extension("done");
    wait(|| done.exists());
    is_refused(answer(&std::fs::read_to_string(done).unwrap()), "detached");
}

fn acp_reply(app: &App, id: &str, text: &str) -> String {
    app.ok(
        "POST",
        &format!("/v1/acp/sessions/{id}/prompt?wait=true&timeout=30000"),
        json!({"text": text}),
    );
    let s = app.ok("GET", &format!("/v1/acp/sessions/{id}"), Value::Null);
    s["lastReply"].as_str().unwrap_or_default().to_string()
}

#[test]
fn an_acp_agent_and_the_commands_it_runs_are_its_session() {
    let fx = common::Fx::new("caller-acp-files", 0);
    let start = fx.base.join("goose.sh");
    let ready = fx.base.join("ask.sh");
    let out = fx.base.join("agent.out");
    let text = format!(
        "sh {} > {1}.part 2>&1; mv {1}.part {1}; exec '{2}' acp-stub\n",
        ready.display(),
        out.display(),
        bin()
    );
    std::fs::write(&start, text).unwrap();
    let cmd = format!("sh {}", start.display());
    let app = App::with_env(
        "caller-acp",
        json!({"autoConcurrency": 0}),
        &[("OVERSEER_ACP_GOOSE", cmd.as_str())],
    );
    let ask = quietly(&curl(&app, "PUT", "/v1/tasks/agent-tasks", OFF));
    std::fs::write(&ready, format!("{ask}\n")).unwrap();
    let s = id(&app.ok(
        "POST",
        "/v1/acp/sessions",
        json!({"agent": "goose", "cwd": app.fx.wt.to_string_lossy()}),
    ));
    wait(|| app.ok("GET", &format!("/v1/acp/sessions/{s}"), Value::Null)["state"] == "ready");
    is_refused(
        answer(&std::fs::read_to_string(&out).unwrap()),
        "the ACP agent",
    );
    let in_acp = |script: &str| {
        std::fs::write(&ready, format!("{script}\n")).unwrap();
        let r = acp_reply(&app, &s, &format!("term sh {}", ready.display()));
        r.strip_prefix("term:0:")
            .unwrap_or_else(|| panic!("{r}"))
            .to_string()
    };
    is_refused(answer(&in_acp(&ask)), "its command");

    let line = {
        let t = agent(&app, "Other").task;
        wait_for(|| app.task(&t)["lineId"].as_str().map(String::from))
    };
    let pin = in_acp(&format!("'{}' pin {line} 2>&1; true", bin()));
    assert!(pin.contains("is for the user"), "{pin}");
    if cfg!(target_os = "linux") {
        let left = app.fx.base.join("left");
        let ask = curl(&app, "PUT", "/v1/tasks/agent-tasks", OFF);
        let late = app.fx.base.join("left.sh");
        let text = format!("sleep 1; {ask} > {0}; mv {0} {0}.done\n", left.display());
        std::fs::write(&late, text).unwrap();
        in_acp(&format!(
            "setsid sh {} > /dev/null 2>&1 & sleep 0.5",
            late.display()
        ));
        let done = left.with_extension("done");
        wait(|| done.exists());
        let got = std::fs::read_to_string(done).unwrap();
        is_refused(answer(&got), "what its command left");
    }
}

#[test]
fn commands_that_act_without_the_daemon_are_for_the_user_too() {
    let app = App::new("caller-cli", json!({"autoConcurrency": 0}));
    let a = agent(&app, "Mine");
    let line = wait_for(|| app.task(&a.task)["lineId"].as_str().map(String::from));
    for cmd in [
        "pin",
        "close --yes",
        "hold --yes",
        "resume",
        "link",
        "uninstall --apply",
    ] {
        let (name, flag) = cmd.split_once(' ').unwrap_or((cmd, ""));
        let more = if name == "link" { "AB-1" } else { flag };
        let line = if name == "uninstall" { "" } else { &line };
        let script = format!("'{}' {name} {line} {more}; echo \"exit $?\"", bin());
        let out = run_in(&app, &a.term, "run ", &script);
        assert!(out.contains("is for the user"), "{cmd}: {out}");
        assert!(out.contains("exit 1"), "{cmd}: {out}");
    }
    let mut c = std::process::Command::new(bin());
    app.fx.env(&mut c);
    assert!(c.args(["pin", &line]).status().unwrap().success());
    let mut c = std::process::Command::new(bin());
    app.fx.env(&mut c);
    c.env("OVERSEER_TASK_ID", "another-daemons-task");
    assert!(c.args(["pin", &line, "--off"]).status().unwrap().success());
}

#[test]
fn a_task_is_merged_only_once_its_branch_is() {
    let app = App::new("caller-merged", json!({"autoConcurrency": 0}));
    let a = agent(&app, "Mine");
    let t = app.task(&a.task);
    let (wt, path) = (
        std::path::PathBuf::from(t["worktreePath"].as_str().unwrap()),
        format!("/v1/tasks/{}", a.task),
    );
    std::fs::write(wt.join("new.txt"), "x").unwrap();
    git(&wt, &["add", "new.txt"]);
    git(&wt, &["commit", "-qm", "feat: new"]);
    let (code, v) = a.sends("PATCH", &path, json!({"status": "merged"}));
    assert_eq!(code, 409, "{v}");
    assert!(
        v["error"].as_str().unwrap().contains("is not merged into"),
        "{v}"
    );
    assert_ne!(app.task(&a.task)["status"], "merged");
    is_refused(
        a.sends("PATCH", &path, json!({"status": "completed"})),
        "closing",
    );
}

#[test]
fn an_agent_reads_the_sessions_and_reviews_of_its_own_project() {
    let app = App::new("caller-reads", json!({"autoConcurrency": 0}));
    let a = agent(&app, "Mine");
    let far = app.fx.base.join("far");
    std::fs::create_dir_all(&far).unwrap();
    git(&far, &["init", "-q", "-b", "main"]);
    let who = ["-c", "user.name=t", "-c", "user.email=t@t"];
    let commit = ["commit", "-q", "--allow-empty", "-m", "init"];
    git(&far, &[&who[..], &commit[..]].concat());
    let far = far.to_string_lossy().into_owned();
    let term = id(&app.ok("POST", "/v1/terms", json!({"cwd": far, "agent": "claude"})));
    let in_term = |term: &str| {
        let all = app.ok("GET", "/v1/lines", Value::Null);
        let l = all
            .as_array()?
            .iter()
            .find(|l| l["local"]["termId"] == term)?;
        Some(id(&l["line"]))
    };
    let theirs = wait_for(|| in_term(&term));
    let own = wait_for(|| in_term(&a.term));
    for what in ["chat", "screen", "diff", "activity"] {
        let get = |l: &str| a.sends("GET", &format!("/v1/lines/{l}/{what}"), json!({}));
        is_refused(get(&theirs), what);
        let (code, v) = get(&own);
        assert_ne!(code, 403, "{what}: {v}");
    }
    is_refused(
        a.sends("GET", &format!("/v1/review?worktree={far}"), json!({})),
        "review",
    );
    let (code, v) = a.sends("GET", &format!("/v1/review?task={}", a.task), json!({}));
    assert_eq!(code, 200, "{v}");
    let own = app.task(&a.task)["worktreePath"]
        .as_str()
        .unwrap()
        .to_string();
    let map = |with: &str| {
        let t = format!("/v1/review/map?task={}&with={with}", a.task);
        a.sends("GET", &t, json!({}))
    };
    is_refused(map(&far), "map");
    assert_eq!(map(&own).0, 200);
    let git = |wt: &str| a.sends("GET", &format!("/v1/git/status?worktree={wt}"), json!({}));
    is_refused(git(&far), "git");
    assert_eq!(git(&own).0, 200);
    let graph = |p: &str| {
        let p = p.replace('/', "%2F");
        a.sends("GET", &format!("/v1/projects/{p}/graph"), json!({}))
    };
    is_refused(graph(&far), "graph");
    assert_eq!(graph(&app.fx.wt.to_string_lossy()).0, 200);
}

fn runs_line(app: &App, line: &str) -> bool {
    let all = app.ok("GET", "/v1/lines", Value::Null);
    let l = all.as_array().unwrap().iter();
    let mut l = l.filter(|l| l["line"]["id"] == line);
    l.any(|l| l["local"]["pid"].is_u64())
}

#[test]
fn an_agent_started_from_a_shell_is_its_task_and_the_shell_is_the_user() {
    let app = App::new("caller-shell", json!({"autoConcurrency": 0}));
    let a = agent(&app, "Mine");
    let line = wait_for(|| app.task(&a.task)["lineId"].as_str().map(String::from));
    let sid = {
        let all = app.ok("GET", "/v1/lines", Value::Null);
        let l = all.as_array().unwrap().iter();
        let mut l = l.filter(|l| l["line"]["id"] == line.as_str());
        let l = l.next().unwrap();
        l["line"]["agentSessionId"].as_str().unwrap().to_string()
    };
    app.ok(
        "POST",
        &format!("/v1/terms/{}/kill", a.term),
        json!({"confirm": true}),
    );
    wait(|| !runs_line(&app, &line));
    let wt = app.task(&a.task)["worktreePath"].clone();
    let shell = id(&app.ok(
        "POST",
        "/v1/terms",
        json!({"cwd": wt, "cmd": ["/bin/sh"], "cols": 200, "rows": 30}),
    ));
    let ask = curl(&app, "PUT", "/v1/tasks/agent-tasks", OFF);
    let claude = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/stubs/claude");
    let mut ws = app.ws(&shell);
    send(&mut ws, &format!("{claude} --resume {sid}\r"));
    read_until(&mut ws, "❯");
    wait(|| runs_line(&app, &line));
    is_refused(answer(&run_in(&app, &shell, "run ", &ask)), "in a shell");
    let mut ws = app.ws(&shell);
    send(&mut ws, "\x04");
    wait(|| !runs_line(&app, &line));
    assert_eq!(answer(&run_in(&app, &shell, "", &ask)).0, 200);
}

#[test]
fn a_session_resumed_from_its_held_tab_is_its_task_until_it_quits() {
    let app = App::new("caller-held", json!({"autoConcurrency": 0}));
    let a = agent(&app, "Mine");
    let line = wait_for(|| app.task(&a.task)["lineId"].as_str().map(String::from));
    app.ok(
        "POST",
        &format!("/v1/terms/{}/kill", a.term),
        json!({"confirm": true}),
    );
    let term = resumed(&app, &line);
    wait(|| runs_line(&app, &line));
    app.ok(
        "POST",
        &format!("/v1/lines/{line}/hold?dryRun=false"),
        Value::Null,
    );
    let mut ws = app.ws(&term);
    read_until(&mut ws, "press Enter to resume");
    send(&mut ws, "\r");
    wait(|| runs_line(&app, &line));
    read_until(&mut app.ws(&term), "❯");
    let ask = curl(&app, "PUT", "/v1/tasks/agent-tasks", OFF);
    is_refused(answer(&run_in(&app, &term, "run ", &ask)), "held");
    let mut ws = app.ws(&term);
    send(&mut ws, "\x04");
    wait(|| !runs_line(&app, &line));
    assert_eq!(answer(&run_in(&app, &term, "", &ask)).0, 200);
}

#[test]
fn what_an_agents_variable_does_not_make_an_agent() {
    let app = App::new("caller-var", json!({"autoConcurrency": 0}));
    let a = agent(&app, "Mine");
    let line = wait_for(|| app.task(&a.task)["lineId"].as_str().map(String::from));
    let ask = curl(&app, "PUT", "/v1/tasks/agent-tasks", OFF);
    let wt = app.fx.wt.to_string_lossy().into_owned();
    let shell = id(&app.ok(
        "POST",
        "/v1/terms",
        json!({"cwd": wt, "cmd": ["/bin/sh"], "cols": 200, "rows": 24}),
    ));
    let named = |id: &str, ask: &str| format!("export OVERSEER_TASK_ID={id}\n{ask}");
    let got = run_in(&app, &shell, "", &named(&a.task, &ask));
    assert_eq!(answer(&got).0, 200, "a terminal the user types in: {got}");
    let pin = format!("'{}' pin {line}; echo \"exit $?\"", bin());
    let got = run_in(&app, &shell, "", &named(&a.task, &pin));
    assert!(got.contains("exit 0"), "{got}");

    if cfg!(target_os = "linux") {
        for (id, code) in [(a.task.as_str(), 403), ("another-daemons-task", 200)] {
            let out = std::process::Command::new("setsid")
                .args(["sh", "-c", &named(id, &ask)])
                .output()
                .unwrap();
            let got = String::from_utf8(out.stdout).unwrap();
            assert_eq!(answer(&got).0, code, "{id}: {got}");
        }
    }
}

#[test]
fn a_session_of_the_users_own_with_a_card_is_the_user() {
    let app = App::new("caller-card", json!({"autoConcurrency": 0}));
    let wt = app.fx.wt.to_string_lossy().into_owned();
    let term = id(&app.ok(
        "POST",
        "/v1/terms",
        json!({"cwd": wt, "agent": "claude", "cols": 200, "rows": 24}),
    ));
    let mut ws = app.ws(&term);
    read_until(&mut ws, "❯");
    send(&mut ws, "busy\r");
    wait(|| {
        let all = app.ok("GET", "/v1/tasks", Value::Null);
        all.as_array()
            .unwrap()
            .iter()
            .any(|t| t["origin"] == "session" && t["lineId"].is_string())
    });
    let ask = curl(&app, "PUT", "/v1/tasks/agent-tasks", OFF);
    assert_eq!(answer(&run_in(&app, &term, "run ", &ask)).0, 200);
}

#[test]
fn an_agent_that_quits_after_a_hot_upgrade_leaves_its_shell() {
    let app = App::new("caller-quit", json!({"autoConcurrency": 0}));
    let wt = app.fx.wt.to_string_lossy().into_owned();
    let term = id(&app.ok(
        "POST",
        "/v1/terms",
        json!({"cwd": wt, "agent": "claude", "cols": 200, "rows": 24}),
    ));
    read_until(&mut app.ws(&term), "❯");
    app.ok("POST", "/v1/upgrade", json!({"path": bin(), "force": true}));
    wait_for(|| version(&app.fx.sock).filter(|v| v["epoch"] == 1));
    let mut ws = app.ws(&term);
    send(&mut ws, "\x04");
    read_until(&mut ws, "resume with:");
    send(&mut ws, "echo SHELL-$((40+2))\r");
    read_until(&mut ws, "SHELL-42");
}
