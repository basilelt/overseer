mod common;

use common::{wait_for, App};
use serde_json::{json, Value};

fn app(name: &str) -> App {
    let env = [("SB_STUB_NO_HOOKS", "1"), ("SB_STUB_PROMPTS", "1")];
    App::with_env(name, json!({"autoConcurrency": 0}), &env)
}

fn log(app: &App) -> String {
    std::fs::read_to_string(app.fx.base.join("stub.log")).unwrap_or_default()
}

fn started(app: &App, cmd: &[&str]) -> String {
    let wt = app.fx.wt.to_string_lossy().into_owned();
    let t = app.ok("POST", "/v1/terms", json!({"cwd": wt, "cmd": cmd}));
    t["id"].as_str().unwrap().to_string()
}

fn cmd(app: &App, term: &str) -> Vec<String> {
    let t = app.ok("GET", &format!("/v1/terms/{term}"), Value::Null);
    serde_json::from_value(t["cmd"].clone()).unwrap()
}

fn session_in(app: &App, term: &str) -> Option<String> {
    app.ok("GET", "/v1/lines?all=true", Value::Null)
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["local"]["termId"] == term)
        .map(|l| l["line"]["agentSessionId"].as_str().unwrap().to_string())
}

fn session_about(app: &App, prompt: &str) -> String {
    let mut todo = vec![app.fx.base.join("home/.codex/sessions")];
    while let Some(d) = todo.pop() {
        for e in std::fs::read_dir(d).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                todo.push(p);
            } else if std::fs::read_to_string(&p)
                .unwrap()
                .contains(&format!("\"{prompt}\""))
            {
                let name = p.file_stem().unwrap().to_string_lossy().into_owned();
                return name[name.len() - 36..].to_string();
            }
        }
    }
    panic!("no session about {prompt}");
}

fn times(app: &App, prompt: &str) -> usize {
    log(app).matches(&format!("got: {prompt}\n")).count()
}

fn nap(secs: u64) {
    std::thread::sleep(std::time::Duration::from_secs(secs));
}

fn upgrade(app: &App) {
    let epoch = app.ok("GET", "/v1/version", Value::Null)["epoch"].clone();
    let body = json!({"path": common::bin(), "force": true});
    assert_eq!(app.req("POST", "/v1/upgrade", body).0, 202);
    wait_for(|| common::version(&app.fx.sock).filter(|v| v["epoch"] != epoch));
}

fn hold(app: &App, on: bool) {
    let p = app.fx.base.join("stub.log.hold");
    match on {
        true => std::fs::write(p, "").unwrap(),
        false => std::fs::remove_file(p).unwrap(),
    }
}

fn at_the_trust_question(app: &App, term: &str) {
    let mut ws = app.ws(term);
    common::read_until(&mut ws, "Trust and continue");
}

fn trusted(app: &App, term: &str) {
    at_the_trust_question(app, term);
    common::send(&mut app.ws(term), "\r");
}

fn task(app: &App, title: &str, in_place: bool) -> (String, String) {
    let wt = app.fx.wt.to_string_lossy().into_owned();
    let t = app.ok(
        "POST",
        "/v1/tasks",
        json!({"title": title, "project": wt, "agent": "codex"}),
    );
    let id = t["id"].as_str().unwrap().to_string();
    let body = json!({"inPlace": in_place});
    let t = app.ok("POST", &format!("/v1/tasks/{id}/start"), body);
    (id, t["termId"].as_str().unwrap().to_string())
}

fn begun_elsewhere(app: &App, n: u32, words: &str) -> String {
    let sid = format!("eeeeeeee-0000-4000-8000-{n:012}");
    let at = overseer::util::format_rfc3339(overseer::util::now_ms());
    let dir = app.fx.base.join("home/.codex/sessions/2026/12/31");
    std::fs::create_dir_all(&dir).unwrap();
    let meta = json!({"timestamp": at, "type": "session_meta", "payload": {"id": sid, "timestamp": at, "cwd": app.fx.wt, "source": "vscode"}});
    let msg = json!({"timestamp": at, "type": "event_msg", "payload": {"type": "user_message", "message": words}});
    let file = dir.join(format!("rollout-2026-12-31T00-00-00-{sid}.jsonl"));
    std::fs::write(file, format!("{meta}\n{msg}\n")).unwrap();
    sid
}

#[test]
fn codex_sessions_started_together_are_each_matched_and_resumed_without_their_prompt() {
    let mut app = app("rp-together");
    let terms = ["fix the header", "fix the footer"].map(|p| (p, started(&app, &["codex", p])));
    wait_for(|| terms.iter().all(|(p, _)| times(&app, p) == 1).then_some(()));
    for (p, term) in &terms {
        let sid = wait_for(|| session_in(&app, term));
        assert_eq!(sid, session_about(&app, p), "{p}");
    }
    std::thread::sleep(std::time::Duration::from_secs(2));
    for _ in 0..2 {
        app.crash_and_restart();
        for (p, term) in &terms {
            assert_eq!(
                cmd(&app, term),
                ["codex", "resume", &session_about(&app, p)]
            );
        }
        std::thread::sleep(std::time::Duration::from_secs(2));
    }
    assert!(
        terms.iter().all(|(p, _)| times(&app, p) == 1),
        "{}",
        log(&app)
    );
}

#[test]
fn a_crash_before_a_codex_session_is_matched_does_not_send_its_prompt_again() {
    let mut app = app("rp-early");
    for round in 0..3 {
        let p = format!("look at round {round}");
        let term = started(&app, &["codex", "-m", "gpt-5.4", &p]);
        wait_for(|| (times(&app, &p) == 1).then_some(()));
        app.crash_and_restart();
        let sid = session_about(&app, &p);
        assert_eq!(cmd(&app, &term), ["codex", "resume", "-m", "gpt-5.4", &sid]);
        wait_for(|| session_in(&app, &term).filter(|s| *s == sid));
        assert_eq!(times(&app, &p), 1, "{}", log(&app));
    }
}

#[test]
fn codex_sessions_that_cannot_be_told_apart_come_back_with_the_list_to_choose_from() {
    let mut app = app("rp-same");
    let terms = [(); 2].map(|()| started(&app, &["codex", "same words"]));
    wait_for(|| (times(&app, "same words") == 2).then_some(()));
    std::thread::sleep(std::time::Duration::from_secs(3));
    for t in &terms {
        assert_eq!(session_in(&app, t), None, "not guessed");
    }
    for _ in 0..2 {
        app.crash_and_restart();
        for t in &terms {
            assert_eq!(cmd(&app, t), ["codex", "resume"]);
        }
        std::thread::sleep(std::time::Duration::from_secs(2));
    }
    assert_eq!(times(&app, "same words"), 2, "{}", log(&app));
}

#[test]
fn only_the_terminal_in_which_a_session_is_picked_is_linked_to_it() {
    let mut app = app("rp-pick");
    let terms = [(); 2].map(|()| started(&app, &["codex", "same words"]));
    wait_for(|| (times(&app, "same words") == 2).then_some(()));
    app.crash_and_restart();
    let sid = session_about(&app, "same words");
    let mut ws = app.ws(&terms[0]);
    common::send(&mut ws, &format!("switch {sid}\r"));
    common::send(&mut ws, "go on\r");
    wait_for(|| session_in(&app, &terms[0]).filter(|s| *s == sid));
    std::thread::sleep(std::time::Duration::from_secs(3));
    assert_eq!(session_in(&app, &terms[1]), None, "not by elimination");
    drop(ws);
    app.crash_and_restart();
    assert_eq!(cmd(&app, &terms[0]), ["codex", "resume", &sid]);
    assert_eq!(cmd(&app, &terms[1]), ["codex", "resume"]);
}

#[test]
fn a_hot_upgrade_keeps_codex_sessions_linked_to_their_terminals() {
    let mut app = app("rp-upgrade");
    let terms = ["one thing", "another thing"].map(|p| (p, started(&app, &["codex", p])));
    for (_, term) in &terms {
        wait_for(|| session_in(&app, term));
    }
    upgrade(&app);
    for (p, term) in &terms {
        let sid = wait_for(|| session_in(&app, term));
        assert_eq!(sid, session_about(&app, p));
        assert_eq!(cmd(&app, term), ["codex", p], "still the same process");
    }
    std::thread::sleep(std::time::Duration::from_secs(2));
    app.crash_and_restart();
    for (p, term) in &terms {
        assert_eq!(
            cmd(&app, term),
            ["codex", "resume", &session_about(&app, p)]
        );
        assert_eq!(times(&app, p), 1, "{}", log(&app));
    }
}

#[test]
fn a_codex_that_was_told_nothing_never_takes_the_session_of_another_one() {
    let app = app("rp-idle");
    let idle = started(&app, &["codex"]);
    let dir = app.fx.base.join("home/.codex/sessions/2099/01/01");
    std::fs::create_dir_all(&dir).unwrap();
    let sid = "eeeeeeee-0000-4000-8000-000000000077";
    let at = "2099-01-01T00:00:00Z";
    let meta = json!({"timestamp": at, "type": "session_meta", "payload": {"id": sid, "timestamp": at, "cwd": app.fx.wt, "source": "vscode"}});
    let file = dir.join(format!("rollout-2099-01-01T00-00-00-{sid}.jsonl"));
    std::fs::write(file, format!("{meta}\n")).unwrap();
    let listed = |v: &Value| v.to_string().contains(sid);
    wait_for(|| listed(&app.ok("GET", "/v1/lines?all=true", Value::Null)).then_some(()));
    std::thread::sleep(std::time::Duration::from_secs(3));
    assert_eq!(session_in(&app, &idle), None);
}

#[test]
fn a_codex_task_that_got_its_prompt_is_resumed_and_not_started_again() {
    let mut app = app("rp-task");
    let wt = app.fx.wt.to_string_lossy().into_owned();
    let t = app.ok(
        "POST",
        "/v1/tasks",
        json!({"title": "tidy the menu", "project": wt, "agent": "codex"}),
    );
    let id = t["id"].as_str().unwrap();
    let t = app.ok("POST", &format!("/v1/tasks/{id}/start"), json!({}));
    let term = t["termId"].as_str().unwrap().to_string();
    wait_for(|| (times(&app, "tidy the menu") == 1).then_some(()));
    app.crash_and_restart();
    let sid = session_about(&app, "tidy the menu");
    let c = wait_for(|| Some(cmd(&app, &term)).filter(|c| c.contains(&sid)));
    assert_eq!(c[1], "resume");
    wait_for(|| session_in(&app, &term).filter(|s| *s == sid));
    std::thread::sleep(std::time::Duration::from_secs(4));
    assert_eq!(times(&app, "tidy the menu"), 1, "{}", log(&app));
    let t = app.task(id);
    assert_eq!(
        (&t["status"], &t["termId"]),
        (&json!("in_progress"), &json!(term))
    );
}

#[test]
fn a_codex_task_whose_session_file_was_only_just_created_is_not_started_again() {
    let mut app = app("rp-empty");
    let wt = app.fx.wt.to_string_lossy().into_owned();
    let t = app.ok(
        "POST",
        "/v1/tasks",
        json!({"title": "sort the list", "project": wt, "agent": "codex"}),
    );
    let id = t["id"].as_str().unwrap();
    let t = app.ok("POST", &format!("/v1/tasks/{id}/start"), json!({}));
    let term = t["termId"].as_str().unwrap().to_string();
    wait_for(|| (times(&app, "sort the list") == 1).then_some(()));
    app.kill_daemon();
    let sid = session_about(&app, "sort the list");
    let mut todo = vec![app.fx.base.join("home/.codex/sessions")];
    while let Some(d) = todo.pop() {
        for p in std::fs::read_dir(d).unwrap().flatten().map(|e| e.path()) {
            match p.is_dir() {
                true => todo.push(p),
                false if p.to_string_lossy().contains(&sid) => std::fs::write(p, "").unwrap(),
                false => {}
            }
        }
    }
    app.crash_and_restart();
    let c = wait_for(|| Some(cmd(&app, &term)).filter(|c| c.len() > 1));
    assert_eq!(c[1], "resume", "{c:?}");
    for _ in 0..2 {
        nap(4);
        assert_eq!(times(&app, "sort the list"), 1, "{}", log(&app));
        app.crash_and_restart();
        assert_eq!(cmd(&app, &term)[1], "resume", "still the list");
    }
    upgrade(&app);
    nap(4);
    assert_eq!(times(&app, "sort the list"), 1, "{}", log(&app));
}

#[test]
fn two_tasks_with_the_same_words_are_never_told_them_again() {
    let mut app = app("rp-twins");
    hold(&app, true);
    let terms = [(); 2].map(|()| task(&app, "tidy it", true).1);
    for t in &terms {
        trusted(&app, t);
    }
    wait_for(|| (times(&app, "tidy it") == 2).then_some(()));
    hold(&app, false);
    for _ in 0..3 {
        app.crash_and_restart();
        nap(3);
        assert_eq!(times(&app, "tidy it"), 2, "{}", log(&app));
    }
}

#[test]
fn a_task_still_at_the_trust_question_gets_its_prompt_once_whatever_else_began_in_its_folder() {
    let mut app = app("rp-waiting");
    hold(&app, true);
    let first = task(&app, "first job", true).1;
    let second = task(&app, "second job", true).1;
    trusted(&app, &first);
    wait_for(|| (times(&app, "first job") == 1).then_some(()));
    at_the_trust_question(&app, &second);
    begun_elsewhere(&app, 2, "something else entirely");
    hold(&app, false);
    app.crash_and_restart();
    wait_for(|| (times(&app, "second job") == 1).then_some(()));
    app.crash_and_restart();
    nap(4);
    let sent = (times(&app, "first job"), times(&app, "second job"));
    assert_eq!(sent, (1, 1), "{}", log(&app));
}

#[test]
fn a_command_whose_agent_never_took_its_prompt_is_started_with_it_again() {
    let mut app = app("rp-held");
    hold(&app, true);
    let term = started(&app, &["codex", "fresh words"]);
    at_the_trust_question(&app, &term);
    begun_elsewhere(&app, 3, "something else entirely");
    nap(2);
    hold(&app, false);
    app.crash_and_restart();
    wait_for(|| (times(&app, "fresh words") == 1).then_some(()));
    nap(2);
    app.crash_and_restart();
    let sid = session_about(&app, "fresh words");
    assert_eq!(cmd(&app, &term), ["codex", "resume", &sid]);
    nap(2);
    assert_eq!(times(&app, "fresh words"), 1, "{}", log(&app));
}

#[test]
fn a_prompt_that_starts_with_a_dash_is_not_kept_as_an_option() {
    let mut app = app("rp-dash");
    started(&app, &["codex", "--", "- mend the header"]);
    started(&app, &["claude", "--", "- mend the footer"]);
    let runs = |app: &App, w: &str| {
        let log = log(app);
        let run = |l: &&str| l.contains(w) && !l.contains(" got: ");
        log.lines().filter(run).count()
    };
    wait_for(|| ((runs(&app, "header"), runs(&app, "footer")) == (1, 1)).then_some(()));
    nap(3);
    app.crash_and_restart();
    nap(3);
    assert_eq!(
        (runs(&app, "header"), runs(&app, "footer")),
        (1, 1),
        "{}",
        log(&app)
    );
}

#[test]
fn a_session_of_another_program_is_not_taken_for_the_one_picked_in_the_list() {
    let mut app = app("rp-other");
    let terms = [(); 2].map(|()| started(&app, &["codex", "same words"]));
    wait_for(|| (times(&app, "same words") == 2).then_some(()));
    app.crash_and_restart();
    let mut ws = app.ws(&terms[0]);
    common::send(&mut ws, "\r");
    nap(1);
    let other = begun_elsewhere(&app, 1, "something else entirely");
    let known = |v: Value| v.to_string().contains(&other);
    wait_for(|| known(app.ok("GET", "/v1/lines?all=true", Value::Null)).then_some(()));
    nap(3);
    assert_eq!(session_in(&app, &terms[0]), None);
}

#[test]
fn a_fork_is_matched_with_its_own_session_and_not_the_one_it_starts_from() {
    let mut app = app("rp-fork");
    let old = begun_elsewhere(&app, 4, "older words");
    nap(3);
    let fork = |words: &str| started(&app, &["codex", "fork", &old, words]);
    let term = fork("branch words");
    let sid = wait_for(|| session_in(&app, &term));
    assert_eq!(sid, session_about(&app, "branch words"));
    let cut = fork("more words");
    wait_for(|| (times(&app, "more words") == 1).then_some(()));
    app.crash_and_restart();
    assert_eq!(cmd(&app, &term), ["codex", "resume", &sid]);
    let c = cmd(&app, &cut);
    let own = ["codex", "resume", &session_about(&app, "more words")];
    assert!(c == own || c == ["codex", "resume"], "{c:?}");
    nap(2);
    assert_eq!(times(&app, "more words"), 1, "{}", log(&app));
}

#[test]
fn a_claude_told_its_first_words_in_its_command_is_not_told_them_again() {
    let sid = "abababab-0000-4000-8000-000000000016";
    let env = [("SB_STUB_SESSION", sid)];
    let mut app = App::with_env("rp-claude", json!({"autoConcurrency": 0}), &env);
    std::fs::write(app.fx.base.join("stub.log.trust"), "").unwrap();
    let term = started(&app, &["claude", "claude words"]);
    wait_for(|| log(&app).contains("claude words").then_some(()));
    nap(2);
    app.crash_and_restart();
    let c = cmd(&app, &term);
    let known = c.iter().any(|a| a == sid) || c.last().unwrap() == "--resume";
    assert!(known, "{c:?}");
    assert_eq!(log(&app).matches("claude words").count(), 1);
}

#[test]
fn a_normal_stop_and_start_resumes_the_session() {
    let mut app = app("rp-calm");
    let term = started(&app, &["codex", "calm words"]);
    wait_for(|| (times(&app, "calm words") == 1).then_some(()));
    let pid = app.daemon_pid() as i32;
    unsafe { libc::kill(pid, libc::SIGTERM) };
    nap(1);
    app.crash_and_restart();
    let sid = session_about(&app, "calm words");
    assert_eq!(cmd(&app, &term), ["codex", "resume", &sid]);
    nap(2);
    assert_eq!(times(&app, "calm words"), 1);
}

#[test]
fn no_agent_gets_the_prompt_of_its_command_again_after_a_crash() {
    let mut app = app("rp-agents");
    let agents = overseer::agents::AGENTS
        .iter()
        .filter(|a| a.coding() && (a.prompt.is_some() || a.positional_prompt));
    let mut n = 0;
    for a in agents {
        let words = format!("words for {}", a.id);
        let mut c = vec![a.bin];
        c.extend(a.prompt);
        c.push(&words);
        started(&app, &c);
        n += 1;
    }
    assert!(n >= 6, "{n}");
    let starts = |app: &App| log(app).lines().filter(|l| !l.contains(" got: ")).count();
    wait_for(|| (starts(&app) >= n).then_some(()));
    for _ in 0..2 {
        app.crash_and_restart();
        std::thread::sleep(std::time::Duration::from_secs(3));
    }
    for a in overseer::agents::AGENTS {
        let words = format!("words for {}", a.id);
        let sent = log(&app)
            .lines()
            .filter(|l| l.contains(&words) && !l.contains(" got: "))
            .count();
        assert!(sent <= 1, "{}: {}", a.id, log(&app));
    }
}
