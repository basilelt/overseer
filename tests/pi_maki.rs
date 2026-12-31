mod common;

use common::{bin, strs, wait, wait_for, App};
use serde_json::{json, Value};
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

const REPLY: &str = "Done after the tool.";

fn home(app: &App) -> PathBuf {
    app.fx.base.join("home")
}

fn wt(app: &App) -> String {
    app.fx.wt.to_string_lossy().into_owned()
}

fn write(p: PathBuf, text: &str) {
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

/// A session recorded with the real program, as session `id` of `cwd`.
fn record(app: &App, agent: &str, id: &str, cwd: &str) {
    let (file, known, to) = match agent {
        "pi" => (
            "pi/session.jsonl",
            "7d1f7a52-1c1e-4b7a-9d3e-0a1b2c3d4e5f",
            format!(".pi/agent/sessions/--w--/2026-12-31T14-44-13-427Z_{id}.jsonl"),
        ),
        _ => (
            "maki/CiZz9LS4YpqDj6PgdqZAX.jsonl",
            "CiZz9LS4YpqDj6PgdqZAX",
            format!(".local/state/maki/sessions/{id}.jsonl"),
        ),
    };
    let text = std::fs::read_to_string(format!("tests/fixtures/{file}")).unwrap();
    write(
        home(app).join(to),
        &text.replace(known, id).replace("/w/app", cwd),
    );
}

fn hook(app: &App, agent: &str, event: &str, pid: u64, stdin: Value) {
    let mut c = Command::new(bin());
    app.fx.env(&mut c);
    let mut child = c
        .args(["hook", agent, event, &pid.to_string()])
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    let mut to = child.stdin.take().unwrap();
    to.write_all(stdin.to_string().as_bytes()).unwrap();
    drop(to);
    assert!(child.wait().unwrap().success());
}

fn lines(app: &App, agent: &str) -> Vec<Value> {
    let all = app.ok("GET", "/v1/lines?all=true", Value::Null);
    let all = all.as_array().unwrap().iter();
    all.filter(|l| l["line"]["agent"] == agent)
        .cloned()
        .collect()
}

fn line(app: &App, agent: &str, sid: &str) -> Option<Value> {
    let all = lines(app, agent);
    let mut all = all.into_iter();
    all.find(|l| l["line"]["agentSessionId"] == sid)
}

fn term(app: &App, id: &str) -> Value {
    app.ok("GET", &format!("/v1/terms/{id}"), Value::Null)
}

fn pid(app: &App, id: &str) -> u64 {
    wait_for(|| term(app, id)["pid"].as_u64().filter(|p| *p > 0))
}

fn after(cmd: &[String], flag: &str) -> Option<String> {
    let i = cmd.iter().position(|a| a == flag)?;
    cmd.get(i + 1).cloned()
}

fn follows_a_session(agent: &str, start: Value, options: &[&str], resume: &str, title: &str) {
    let mut app = App::new(&format!("{agent}-line"), json!({}));
    let cwd = wt(&app);
    let mut body = start;
    body["cwd"] = json!(cwd);
    body["agent"] = json!(agent);
    let t = app.ok("POST", "/v1/terms", body);
    let cmd = strs(&t["cmd"]);
    let sid = after(&cmd, "--session-id").unwrap();
    assert_eq!(cmd[0], agent);
    assert!(cmd.windows(options.len()).any(|w| w == options), "{cmd:?}");
    let tid = t["id"].as_str().unwrap().to_string();
    let pid = pid(&app, &tid);

    let extra = match agent {
        "pi" => json!({"session_id": sid, "cwd": cwd, "argv": &cmd[1..]}),
        _ => json!({"session_id": sid}),
    };
    hook(&app, agent, "SessionStart", pid, extra);
    wait(|| line(&app, agent, &sid).is_some_and(|l| l["local"]["termId"] == tid.as_str()));

    record(&app, agent, &sid, &cwd);
    let l = wait_for(|| line(&app, agent, &sid).filter(|l| l["local"]["title"] == title));
    assert_eq!(lines(&app, agent).len(), 1, "one row for one session");
    assert_eq!(l["local"]["termId"], tid.as_str());
    let command = l["local"]["resumeCommand"].as_str().unwrap();
    assert_eq!(command, format!("cd {cwd} && {resume} {sid}"));
    let line_id = l["line"]["id"].as_str().unwrap();
    let chat = app.ok("GET", &format!("/v1/lines/{line_id}/chat"), Value::Null);
    let e = chat["entries"].as_array().unwrap();
    assert_eq!(
        (&e[0]["kind"], &e[0]["text"]),
        (&json!("user"), &json!(title))
    );
    assert_eq!(e[2]["tool"]["kind"], "bash");
    assert!(e[3]["text"].as_str().unwrap().starts_with(REPLY));
    let act = app.ok("GET", &format!("/v1/lines/{line_id}/activity"), Value::Null);
    assert_eq!(act["transcript"], true);

    let now = |want: (bool, bool)| {
        wait(|| {
            line(&app, agent, &sid).is_some_and(|l| {
                (l["local"]["busy"] == true, l["local"]["needsInput"] == true) == want
            })
        })
    };
    let ask = if agent == "pi" {
        "Elicitation"
    } else {
        "PermissionRequest"
    };
    hook(
        &app,
        agent,
        "UserPromptSubmit",
        pid,
        json!({"session_id": sid}),
    );
    now((true, false));
    hook(&app, agent, ask, pid, json!({"session_id": sid}));
    wait(|| line(&app, agent, &sid).is_some_and(|l| l["local"]["needsInput"] == true));
    hook(&app, agent, "Stop", pid, json!({"session_id": sid}));
    now((false, false));

    std::thread::sleep(std::time::Duration::from_secs(3));
    app.crash_and_restart();
    let again = wait_for(|| {
        let c = strs(&term(&app, &tid)["cmd"]);
        let back = after(&c, resume.rsplit(' ').next().unwrap());
        (back.as_deref() == Some(sid.as_str())).then_some(c)
    });
    assert!(!again.contains(&"--".to_string()), "{again:?}");
    assert!(
        again.windows(options.len()).any(|w| w == options),
        "{again:?}"
    );
    wait(|| line(&app, agent, &sid).is_some_and(|l| l["local"]["termId"] == tid.as_str()));
}

#[test]
fn a_pi_session_is_followed_from_its_start_to_after_a_crash() {
    follows_a_session(
        "pi",
        json!({"model": "fake/one", "effort": "low"}),
        &["--model", "fake/one", "--thinking", "low"],
        "pi --model fake/one --thinking low --session-id",
        "RUN sleep 3",
    );
}

#[test]
fn a_maki_session_is_followed_from_its_start_to_after_a_crash() {
    follows_a_session(
        "maki",
        json!({"model": "fake/one"}),
        &["-m", "fake/one"],
        "maki --yolo -m fake/one --resume",
        "RUN touch x9",
    );
}

#[test]
fn a_run_nobody_can_type_in_is_not_a_session() {
    let app = App::new("pi-maki-headless", json!({}));
    let cwd = wt(&app);
    for (agent, id) in [
        ("pi", "11111111-1c1e-4b7a-9d3e-0a1b2c3d4e5f"),
        ("maki", "8YmYUAC5"),
    ] {
        record(&app, agent, id, &cwd);
        wait(|| line(&app, agent, id).is_some());
        hook(
            &app,
            agent,
            "Headless",
            u64::from(std::process::id()),
            json!({"session_id": id, "cwd": cwd}),
        );
        wait(|| line(&app, agent, id).is_none());
    }
}

#[test]
fn a_maki_session_out_of_sight_keeps_its_state_and_gets_nothing_typed() {
    let app = App::new("maki-behind", json!({}));
    let cwd = wt(&app);
    let t = app.ok("POST", "/v1/terms", json!({"agent": "maki", "cwd": cwd}));
    let tid = t["id"].as_str().unwrap().to_string();
    let own = pid(&app, &tid);
    let (front, back) = ("8YmYUAC5", "9YmYUAC6");
    for id in [front, back] {
        record(&app, "maki", id, &cwd);
    }
    let send = |event: &str, id: &str, behind: bool| {
        let v = json!({"session_id": id, "cwd": cwd, "behind": behind});
        hook(&app, "maki", event, own, v);
        std::thread::sleep(std::time::Duration::from_millis(20));
    };
    let at = |id: &str| line(&app, "maki", id).map_or(Value::Null, |l| l["local"].clone());
    send("SessionStart", back, false);
    send("UserPromptSubmit", back, false);
    wait(|| at(back)["termId"] == tid.as_str());
    send("SessionStart", front, false);
    send("PermissionRequest", back, true);
    wait(|| at(front)["termId"] == tid.as_str() && at(back)["needsInput"] == true);
    let b = line(&app, "maki", back).unwrap();
    assert!(
        b["local"]["termId"].is_null() && b["local"]["busy"] == true,
        "{b}"
    );
    assert_eq!(b["line"]["state"], "active");
    let id = b["line"]["id"].as_str().unwrap();
    let r = app.ok(
        "POST",
        "/v1/broadcast",
        json!({"lineIds": [id], "text": "hello"}),
    );
    assert_eq!(r["results"][0]["result"], "skipped", "{r}");
    let (code, v) = app.req("POST", &format!("/v1/lines/{id}/close"), json!({}));
    assert!(code >= 400, "{code} {v}");
    assert!(v["error"].as_str().unwrap().contains("/sessions"), "{v}");
    assert_eq!(term(&app, &tid)["exited"], false);
    let (code, v) = app.req("POST", &format!("/v1/lines/{id}/resume"), json!({}));
    assert!(
        code >= 400 && v["error"].as_str().unwrap().contains("/sessions"),
        "{v}"
    );
    send("Stop", back, true);
    wait(|| at(back)["busy"] == false && at(back)["needsInput"] == false);
    assert_eq!(at(front)["termId"], tid.as_str());
    send("UserPromptSubmit", back, false);
    wait(|| at(back)["termId"] == tid.as_str() && at(back)["busy"] == true);
}

#[test]
fn a_task_trusts_its_worktree_only_when_the_user_trusted_the_project() {
    let app = App::new("pi-maki-trust", json!({"autoConcurrency": 0}));
    let project = wt(&app);
    let start = |agent: &str| {
        let t = app.ok(
            "POST",
            "/v1/tasks",
            json!({"title": "@notes.md first", "project": project, "agent": agent}),
        );
        let path = format!("/v1/tasks/{}/start", t["id"].as_str().unwrap());
        let s = app.ok("POST", &path, json!({}));
        strs(&term(&app, s["termId"].as_str().unwrap())["cmd"])
    };
    let flag = |agent: &str| {
        if agent == "pi" {
            "--approve"
        } else {
            "--trust"
        }
    };
    for agent in ["pi", "maki"] {
        let c = start(agent);
        assert!(!c.contains(&flag(agent).to_string()), "{c:?}");
        assert_eq!(c[c.len() - 2..], ["--", "<prompt>"]);
    }
    write(
        home(&app).join(".pi/agent/trust.json"),
        &json!({ &project: true }).to_string(),
    );
    write(
        home(&app).join(".local/state/maki/trusted-folders.json"),
        &json!({"version": 2, "folders": [{"path": project, "files": []}], "rejected": []})
            .to_string(),
    );
    for agent in ["pi", "maki"] {
        let c = start(agent);
        assert!(c.contains(&flag(agent).to_string()), "{c:?}");
    }
    let log = || std::fs::read_to_string(app.fx.base.join("stub.log")).unwrap_or_default();
    wait(|| log().contains("--  @notes.md first") && log().contains("-- @notes.md first"));
}

#[test]
fn neither_runs_with_fewer_limits_than_the_task_that_delegates() {
    let app = App::with_args("pi-maki-limits", json!({"autoConcurrency": 6}), &[], &[]);
    let project = wt(&app);
    let delegate = |parent: &Value, agent: &str| {
        app.req(
            "POST",
            "/v1/tasks",
            json!({"title": "part", "project": project, "parentId": parent["id"], "origin": "agent",
                   "agent": agent, "status": "auto"}),
        )
    };
    let root = |agent: &str| {
        app.ok(
            "PUT",
            "/v1/agents/settings",
            json!({"agent": "claude", "autoApprove": false}),
        );
        let t = app.ok(
            "POST",
            "/v1/tasks",
            json!({"title": "root", "project": project, "agent": agent}),
        );
        let path = format!("/v1/tasks/{}/start", t["id"].as_str().unwrap());
        app.ok("POST", &path, json!({}));
        t
    };
    let asking = root("claude");
    for agent in ["pi", "maki"] {
        let (code, v) = delegate(&asking, agent);
        assert_eq!(code, 409, "{agent}: {v}");
        assert!(v["error"].as_str().unwrap().contains("ask"), "{v}");
    }
    let (code, v) = app.req(
        "PUT",
        "/v1/agents/settings",
        json!({"agent": "pi", "autoApprove": false}),
    );
    assert_eq!(code, 400, "Pi has nothing to switch off: {v}");
}

#[test]
fn a_read_only_task_gives_them_their_reading_tools_and_a_restart_keeps_them() {
    let mut app = App::new(
        "pi-maki-ro",
        json!({"autoConcurrency": 6, "startArgs": ["--permission-mode", "plan"]}),
    );
    let project = wt(&app);
    app.ok(
        "PUT",
        "/v1/agents/settings",
        json!({"agent": "claude", "autoApprove": false}),
    );
    let root = app.ok(
        "POST",
        "/v1/tasks",
        json!({"title": "root", "project": project, "agent": "claude"}),
    );
    let path = format!("/v1/tasks/{}/start", root["id"].as_str().unwrap());
    app.ok("POST", &path, json!({}));
    write(
        home(&app).join(".pi/agent/trust.json"),
        &json!({ &project: true }).to_string(),
    );
    write(
        home(&app).join(".local/state/maki/trusted-folders.json"),
        &json!({"version": 2, "folders": [{"path": project, "files": []}], "rejected": []})
            .to_string(),
    );
    let mut terms = vec![];
    for (agent, flag, tools) in [
        ("pi", "--tools", "read,grep,find,ls"),
        (
            "maki",
            "--allowed-tools",
            "read,list,glob,grep,index,todo_write,question",
        ),
    ] {
        let t = app.ok(
            "POST",
            "/v1/tasks",
            json!({"title": "part", "project": project, "parentId": root["id"], "origin": "agent",
                   "agent": agent, "status": "auto"}),
        );
        let id = t["id"].as_str().unwrap().to_string();
        let t = wait_for(|| Some(app.task(&id)).filter(|t| t["termId"].is_string()));
        let tid = t["termId"].as_str().unwrap().to_string();
        let c = strs(&term(&app, &tid)["cmd"]);
        assert_eq!(after(&c, flag).as_deref(), Some(tools), "{c:?}");
        for code in ["--yolo", "--approve", "--trust"] {
            assert!(!c.contains(&code.to_string()), "{c:?}");
        }
        assert_eq!(
            c.contains(&"--no-approve".to_string()),
            agent == "pi",
            "{c:?}"
        );
        let sid = after(&c, "--session-id").unwrap();
        record(&app, agent, &sid, t["worktreePath"].as_str().unwrap());
        wait(|| line(&app, agent, &sid).is_some_and(|l| l["local"]["termId"] == tid.as_str()));
        terms.push((tid, flag, tools));
    }
    let init = home(&app).join(".config/maki/init.lua");
    write(init.clone(), "maki.setup({ always_yolo = true })\n");
    let part = json!({"title": "part", "project": project, "parentId": root["id"],
        "origin": "agent", "agent": "maki", "status": "auto"});
    let (code, v) = app.req("POST", "/v1/tasks", part);
    assert_eq!(code, 409, "{v}");
    assert!(v["error"].as_str().unwrap().contains("init.lua"), "{v}");
    std::fs::remove_file(init).unwrap();
    std::thread::sleep(std::time::Duration::from_secs(3));
    app.crash_and_restart();
    for (tid, flag, tools) in terms {
        let c = wait_for(|| {
            let c = strs(&term(&app, &tid)["cmd"]);
            (!c.is_empty() && !c.contains(&"--".to_string())).then_some(c)
        });
        assert_eq!(after(&c, flag).as_deref(), Some(tools), "{c:?}");
        assert!(!c.contains(&"--yolo".to_string()), "{c:?}");
        let ignored = c.iter().filter(|a| *a == "--no-approve").count();
        assert_eq!(ignored, usize::from(flag == "--tools"), "{c:?}");
    }
}

#[test]
fn their_hooks_are_installed_and_removed_over_the_api() {
    let app = App::new("pi-maki-hooks", json!({}));
    let files = [
        home(&app).join(".pi/agent/extensions/overseer.js"),
        home(&app).join(".config/maki/init.lua"),
        home(&app).join(".config/maki/plugin.toml"),
    ];
    let send = |verb: &str| {
        let path = format!("/v1/hooks/{verb}");
        let v = app.ok(
            "POST",
            &path,
            json!({"agents": ["pi", "maki"], "dryRun": false}),
        );
        for r in v["results"].as_array().unwrap() {
            assert!(r["error"].is_null(), "{r}");
        }
    };
    let on = |want: bool| {
        let v = app.ok("GET", "/v1/hooks/status", Value::Null);
        for id in ["pi", "maki"] {
            let rows = v["agents"].as_array().unwrap();
            let row = rows.iter().find(|r| r["agent"] == id).unwrap();
            assert!(row["installed"] == want, "{row}");
        }
    };
    on(false);
    send("install");
    on(true);
    assert!(files.iter().all(|f| f.is_file()));
    send("uninstall");
    on(false);
    assert!(files.iter().all(|f| !f.exists()));
}
