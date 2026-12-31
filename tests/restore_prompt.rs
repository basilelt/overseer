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

fn files_of(app: &App, sid: &str) -> Vec<std::path::PathBuf> {
    let mut todo = vec![app.fx.base.join("home/.codex/sessions")];
    let mut out = vec![];
    while let Some(d) = todo.pop() {
        for p in std::fs::read_dir(d).unwrap().flatten().map(|e| e.path()) {
            match p.is_dir() {
                true => todo.push(p),
                false if p.to_string_lossy().contains(sid) => out.push(p),
                false => {}
            }
        }
    }
    out
}

#[test]
fn a_codex_that_works_in_another_folder_is_matched_and_not_told_its_prompt_again() {
    let mut app = app("rp-folder");
    let other = app.fx.base.join("other");
    std::fs::create_dir_all(&other).unwrap();
    let other = other.to_string_lossy().into_owned();
    let there = started(&app, &["codex", "-C", &other, "words there"]);
    let tree = started(&app, &["codex", "--worktree", "words in a tree"]);
    let there_id = wait_for(|| session_in(&app, &there));
    let tree_id = wait_for(|| session_in(&app, &tree));
    assert_eq!(there_id, session_about(&app, "words there"));
    assert_eq!(tree_id, session_about(&app, "words in a tree"));
    let early = started(&app, &["codex", "-C", &other, "early words"]);
    wait_for(|| (times(&app, "early words") == 1).then_some(()));
    for _ in 0..2 {
        app.crash_and_restart();
        let early_id = session_about(&app, "early words");
        assert_eq!(
            cmd(&app, &there),
            ["codex", "resume", "-C", &other, &there_id]
        );
        assert_eq!(cmd(&app, &tree), ["codex", "resume", &tree_id]);
        assert_eq!(
            cmd(&app, &early),
            ["codex", "resume", "-C", &other, &early_id]
        );
        nap(2);
    }
    for w in ["words there", "words in a tree", "early words"] {
        assert_eq!(times(&app, w), 1, "{}", log(&app));
    }
}

#[test]
fn an_archived_or_deleted_codex_session_is_not_begun_again() {
    let mut app = app("rp-archived");
    let terms = ["archived words", "deleted words", "early archived"].map(|w| {
        let t = started(&app, &["codex", w]);
        wait_for(|| (times(&app, w) == 1).then_some(()));
        (w, t)
    });
    for (_, t) in &terms {
        wait_for(|| session_in(&app, t));
    }
    nap(2);
    let archive = app.fx.base.join("home/.codex/archived_sessions");
    std::fs::create_dir_all(&archive).unwrap();
    for (w, _) in &terms {
        for f in files_of(&app, &session_about(&app, w)) {
            match w.contains("deleted") {
                true => std::fs::remove_file(f).unwrap(),
                false => std::fs::rename(&f, archive.join(f.file_name().unwrap())).unwrap(),
            }
        }
    }
    let late = started(&app, &["codex", "late words"]);
    wait_for(|| (times(&app, "late words") == 1).then_some(()));
    app.kill_daemon();
    for f in files_of(&app, &session_about(&app, "late words")) {
        std::fs::rename(&f, archive.join(f.file_name().unwrap())).unwrap();
    }
    for _ in 0..2 {
        app.crash_and_restart();
        nap(3);
        for (w, t) in &terms {
            assert_eq!(cmd(&app, t), ["codex", "resume"], "{w}");
            assert_eq!(times(&app, w), 1, "{}", log(&app));
        }
        assert_eq!(cmd(&app, &late), ["codex", "resume"]);
        assert_eq!(times(&app, "late words"), 1, "{}", log(&app));
    }
}

#[test]
fn images_in_a_codex_command_are_not_taken_for_its_prompt() {
    let mut app = app("rp-images");
    let term = started(&app, &["codex", "-i", "a.png", "b.png", "--", "see these"]);
    let sid = wait_for(|| session_in(&app, &term));
    nap(2);
    app.crash_and_restart();
    assert_eq!(cmd(&app, &term), ["codex", "resume", &sid]);
    nap(3);
    assert_eq!(times(&app, "see these"), 1, "{}", log(&app));
}

#[test]
fn a_codex_that_works_on_another_machine_is_not_told_its_prompt_again() {
    let mut app = app("rp-remote");
    hold(&app, true);
    started(
        &app,
        &["codex", "--remote", "ws://localhost:1", "far words"],
    );
    let runs = |app: &App| log(app).lines().filter(|l| l.contains("far words")).count();
    wait_for(|| (runs(&app) == 1).then_some(()));
    nap(2);
    app.crash_and_restart();
    nap(3);
    assert_eq!(runs(&app), 1, "{}", log(&app));
}

fn feedback(app: &App, agent: &str) -> String {
    let wt = app.fx.wt.to_string_lossy().into_owned();
    let body =
        json!({"agent": agent, "cwd": wt, "body": "It broke.", "prompt": "Work on @REPORT@ now"});
    let r = app.ok("POST", "/v1/feedback/start", body);
    r["term"]["id"].as_str().unwrap().to_string()
}

#[test]
fn feedback_is_told_to_codex_exactly_once() {
    let mut app = app("rp-feedback");
    let told = |app: &App| log(app).matches(" got: Work on ").count();
    let hidden = |app: &App| log(app).contains("<prompt>");
    let term = feedback(&app, "codex");
    wait_for(|| (told(&app) == 1).then_some(()));
    app.crash_and_restart();
    let c = cmd(&app, &term);
    assert!(c.len() > 2 && c[1] == "resume", "{c:?}");
    nap(3);
    assert_eq!((told(&app), hidden(&app)), (1, false), "{}", log(&app));
    hold(&app, true);
    let held = feedback(&app, "codex");
    at_the_trust_question(&app, &held);
    assert!(cmd(&app, &held).contains(&"<prompt>".to_string()));
    nap(2);
    upgrade(&app);
    nap(2);
    hold(&app, false);
    app.crash_and_restart();
    wait_for(|| (told(&app) == 2).then_some(()));
    app.crash_and_restart();
    nap(3);
    assert_eq!((told(&app), hidden(&app)), (2, false), "{}", log(&app));
}

#[test]
fn feedback_reaches_a_claude_that_was_not_past_its_first_question() {
    let env = [("SB_STUB_LAZY", "1")];
    let mut app = App::with_env("rp-feedback-claude", json!({"autoConcurrency": 0}), &env);
    let trust = app.fx.base.join("stub.log.trust");
    std::fs::write(&trust, "").unwrap();
    feedback(&app, "claude");
    let runs = |app: &App| log(app).matches("Work on ").count();
    wait_for(|| (runs(&app) == 1).then_some(()));
    nap(2);
    app.crash_and_restart();
    wait_for(|| (runs(&app) == 2).then_some(()));
    let log = log(&app);
    let ids: Vec<&str> = log
        .lines()
        .filter_map(|l| l.split("--session-id ").nth(1))
        .collect();
    assert_eq!(ids[0], ids[1], "{log}");
    assert!(!log.contains("<prompt>"));
}

fn two_on_the_list(app: &mut App) -> [String; 2] {
    let terms = [(); 2].map(|()| started(app, &["codex", "same words"]));
    wait_for(|| (times(app, "same words") == 2).then_some(()));
    app.crash_and_restart();
    terms
}

#[test]
fn the_same_message_sent_in_two_terminals_at_once_links_neither() {
    let mut app = app("rp-both");
    let terms = two_on_the_list(&mut app);
    let ids = [1, 2].map(|n| begun_elsewhere(&app, 20 + n, "older words"));
    for (t, id) in terms.iter().zip(&ids) {
        common::send(&mut app.ws(t), &format!("switch {id}\r"));
    }
    nap(1);
    let slow = app.ok("GET", &format!("/v1/terms/{}", terms[0]), Value::Null);
    let slow = slow["pid"].as_i64().unwrap() as i32;
    unsafe { libc::kill(slow, libc::SIGSTOP) };
    for t in &terms {
        common::send(&mut app.ws(t), "go on\r");
    }
    nap(3);
    let seen: Vec<_> = terms.iter().map(|t| session_in(&app, t)).collect();
    unsafe { libc::kill(slow, libc::SIGCONT) };
    assert_eq!(seen, [None, None]);
    wait_for(|| (times(&app, "go on") == 2).then_some(()));
    nap(3);
    for (t, id) in terms.iter().zip(&ids) {
        let s = session_in(&app, t);
        assert!(s.is_none() || s.as_ref() == Some(id), "{s:?}");
    }
    for (t, id) in terms.iter().zip(&ids) {
        nap(7);
        common::send(&mut app.ws(t), "and now this\r");
        wait_for(|| session_in(&app, t).filter(|s| s == id));
    }
}

#[test]
fn words_that_were_shown_before_do_not_link_the_session_of_another_program() {
    let mut app = app("rp-shown");
    let terms = two_on_the_list(&mut app);
    let mut ws = app.ws(&terms[0]);
    common::send(&mut ws, "mouse\r");
    common::send(&mut ws, "exchange\r");
    nap(7);
    common::send(&mut ws, "nomouse\r");
    begun_elsewhere(&app, 31, "exchange");
    nap(4);
    let s = session_in(&app, &terms[0]);
    assert_ne!(s.as_deref(), Some("eeeeeeee-0000-4000-8000-000000000031"));
}

#[test]
fn a_session_picked_in_the_list_stays_linked_after_a_hot_upgrade() {
    let mut app = app("rp-pick-upgrade");
    let terms = two_on_the_list(&mut app);
    let sid = session_about(&app, "same words");
    let mut ws = app.ws(&terms[0]);
    common::send(&mut ws, &format!("switch {sid}\r"));
    common::send(&mut ws, "go on\r");
    wait_for(|| session_in(&app, &terms[0]).filter(|s| *s == sid));
    drop(ws);
    upgrade(&app);
    nap(4);
    assert_eq!(session_in(&app, &terms[0]), Some(sid));
}

#[test]
fn of_two_with_the_same_words_the_one_that_began_is_not_guessed() {
    let mut app = app("rp-one-began");
    hold(&app, true);
    let terms = [(); 2].map(|()| started(&app, &["codex", "same words"]));
    at_the_trust_question(&app, &terms[0]);
    trusted(&app, &terms[1]);
    wait_for(|| (times(&app, "same words") == 1).then_some(()));
    nap(3);
    hold(&app, false);
    app.crash_and_restart();
    for t in &terms {
        assert_eq!(cmd(&app, t), ["codex", "resume"]);
    }
    nap(3);
    assert_eq!(times(&app, "same words"), 1, "{}", log(&app));
}

#[test]
fn a_fork_that_was_told_nothing_yet_is_not_the_session_it_starts_from() {
    let app = app("rp-fork-idle");
    let old = begun_elsewhere(&app, 5, "older words");
    let term = started(&app, &["codex", "fork", &old]);
    let mut ws = app.ws(&term);
    common::read_until(&mut ws, "codex ready");
    nap(4);
    assert_eq!(session_in(&app, &term), None);
    common::send(&mut ws, "branch words\r");
    let sid = wait_for(|| session_in(&app, &term));
    assert_eq!(sid, session_about(&app, "branch words"));
}

#[test]
fn a_claude_that_went_on_with_a_session_is_not_told_its_words_again() {
    let sid = "abababab-0000-4000-8000-000000000017";
    let env = [("SB_STUB_SESSION", sid)];
    let mut app = App::with_env("rp-claude-on", json!({"autoConcurrency": 0}), &env);
    let first = started(&app, &["claude"]);
    wait_for(|| session_in(&app, &first));
    app.ok(
        "POST",
        &format!("/v1/terms/{first}/kill"),
        json!({"confirm": true}),
    );
    nap(2);
    let last = started(&app, &["claude", "-c", "last words"]);
    let named = started(&app, &["claude", "-r", sid, "named words"]);
    let runs = |app: &App, w: &str| log(app).lines().filter(|l| l.contains(w)).count();
    wait_for(|| ((runs(&app, "last words"), runs(&app, "named words")) == (1, 1)).then_some(()));
    std::thread::sleep(std::time::Duration::from_millis(300));
    for _ in 0..2 {
        app.crash_and_restart();
        nap(2);
        let sent = (runs(&app, "last words"), runs(&app, "named words"));
        assert_eq!(sent, (1, 1), "{}", log(&app));
        let c = cmd(&app, &named);
        assert!(c.contains(&sid.to_string()), "{c:?}");
        assert!(!cmd(&app, &last).is_empty());
    }
}

#[test]
fn a_switch_of_gemini_does_not_keep_the_prompt_behind_it() {
    let mut app = app("rp-gemini");
    started(&app, &["gemini", "--sandbox", "gemini words"]);
    let runs = |app: &App| {
        log(app)
            .lines()
            .filter(|l| l.contains("gemini words"))
            .count()
    };
    wait_for(|| (runs(&app) == 1).then_some(()));
    nap(2);
    app.crash_and_restart();
    nap(3);
    assert_eq!(runs(&app), 1, "{}", log(&app));
}

fn told(app: &App, words: &str) -> usize {
    let log = log(app);
    let told = |l: &&str| l.contains(" got: ") && l.contains(words);
    log.lines().filter(told).count()
}

fn tight(mut f: impl FnMut() -> bool) {
    let end = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while !f() {
        assert!(std::time::Instant::now() < end, "timed out");
        std::thread::sleep(std::time::Duration::from_millis(3));
    }
}

fn noted_task(app: &App, title: &str, note: &str) -> (String, String) {
    let wt = app.fx.wt.to_string_lossy().into_owned();
    let new = json!({"title": title, "project": wt, "agent": "codex"});
    let t = app.ok("POST", "/v1/tasks", new);
    let id = t["id"].as_str().unwrap().to_string();
    let say = json!({"body": note});
    app.ok("POST", &format!("/v1/tasks/{id}/messages"), say);
    let start = json!({"inPlace": true});
    let t = app.ok("POST", &format!("/v1/tasks/{id}/start"), start);
    (id, t["termId"].as_str().unwrap().to_string())
}

fn delivered(app: &App, id: &str) -> bool {
    let m = app.ok("GET", &format!("/v1/tasks/{id}/messages"), Value::Null);
    m[0]["delivered"] == true
}

#[test]
fn a_task_that_waits_is_told_its_prompt_when_its_twin_got_the_same_one() {
    let mut app = app("rp-twin-waits");
    hold(&app, true);
    let first = task(&app, "same job", true).1;
    let (id, second) = noted_task(&app, "same job", "for the second");
    at_the_trust_question(&app, &second);
    trusted(&app, &first);
    tight(|| told(&app, "same job") == 1);
    app.kill_daemon();
    hold(&app, false);
    app.crash_and_restart();
    let one = session_about(&app, "same job");
    assert!(cmd(&app, &first).contains(&one));
    wait_for(|| (told(&app, "same job") == 2).then_some(()));
    app.crash_and_restart();
    nap(4);
    let sent = (told(&app, "same job"), told(&app, "for the second"));
    assert_eq!(sent, (2, 1), "{}", log(&app));
    assert!(delivered(&app, &id));
}

#[test]
fn a_waiting_task_is_told_its_prompt_whatever_session_began_beside_it() {
    let mut app = app("rp-beside");
    hold(&app, true);
    let (_, term) = noted_task(&app, "job two", "early words");
    at_the_trust_question(&app, &term);
    begun_elsewhere(&app, 9, "/review the diff");
    let bare = begun_elsewhere(&app, 10, "x");
    let f = files_of(&app, &bare).remove(0);
    let head = std::fs::read_to_string(&f).unwrap();
    std::fs::write(&f, format!("{}\n", head.lines().next().unwrap())).unwrap();
    nap(3);
    hold(&app, false);
    app.crash_and_restart();
    wait_for(|| (told(&app, "job two") == 1).then_some(()));
    nap(2);
    app.crash_and_restart();
    nap(4);
    let sent = (told(&app, "job two"), told(&app, "early words"));
    assert_eq!(sent, (1, 1), "{}", log(&app));
}

#[test]
fn twins_cut_off_right_after_their_enter_are_told_nothing_again() {
    let mut app = app("rp-twin-notes");
    hold(&app, true);
    let tasks = [(); 2].map(|()| noted_task(&app, "same thing", "same note"));
    for (_, t) in &tasks {
        at_the_trust_question(&app, t);
    }
    for (_, t) in &tasks {
        trusted(&app, t);
    }
    tight(|| told(&app, "same thing") == 2);
    app.kill_daemon();
    hold(&app, false);
    for _ in 0..2 {
        app.crash_and_restart();
        nap(5);
        let sent = (told(&app, "same thing"), told(&app, "same note"));
        assert_eq!(sent, (2, 2), "{}", log(&app));
    }
    assert!(tasks.iter().all(|(id, _)| delivered(&app, id)));
}

#[test]
fn a_message_cut_off_right_after_its_enter_is_not_sent_again() {
    let mut app = app("rp-note");
    let sent = |app: &mut App, id: &str, body: &str| {
        std::thread::scope(|s| {
            let a = &*app;
            let post = move || {
                a.req(
                    "POST",
                    &format!("/v1/tasks/{id}/messages"),
                    json!({"body": body}),
                )
            };
            s.spawn(move || std::panic::catch_unwind(std::panic::AssertUnwindSafe(post)));
            tight(|| told(a, body) == 1);
            unsafe { libc::kill(a.daemon_pid() as i32, libc::SIGKILL) };
        });
        app.crash_and_restart();
        nap(5);
        assert_eq!(told(app, body), 1, "{}", log(app));
    };
    let (id, term) = task(&app, "base job", true);
    wait_for(|| session_in(&app, &term));
    for n in 0..3 {
        sent(&mut app, &id, &format!("note {n} words"));
    }
}

#[test]
fn a_task_is_started_again_after_a_crash_right_after_its_start() {
    let mut app = app("rp-at-once");
    hold(&app, true);
    let (id, term) = task(&app, "at once", true);
    app.kill_daemon();
    hold(&app, false);
    app.crash_and_restart();
    wait_for(|| (told(&app, "at once") == 1).then_some(()));
    let t = app.task(&id);
    let now = (t["status"].clone(), t["termId"].clone());
    assert_eq!(now, (json!("in_progress"), json!(term)));
}

fn saved(app: &App) -> Vec<Value> {
    let db = rusqlite::Connection::open(app.fx.state.join("overseer.db")).unwrap();
    db.query_row("SELECT value FROM kv WHERE key = 'saved_terms'", [], |r| {
        r.get::<_, String>(0)
    })
    .ok()
    .and_then(|s| serde_json::from_str(&s).ok())
    .unwrap_or_default()
}

// Three shells and a Codex session, once all of them are written down.
fn four_terminals(app: &App) -> Vec<String> {
    let wt = app.fx.wt.to_string_lossy().into_owned();
    let mut terms = vec![started(app, &["codex", "alpha words"])];
    wait_for(|| session_in(app, &terms[0]));
    for _ in 0..3 {
        let t = app.ok("POST", "/v1/terms", json!({"cwd": wt}));
        terms.push(t["id"].as_str().unwrap().to_string());
    }
    wait_for(|| (saved(app).len() == 4).then_some(()));
    terms
}

// Crashes at once when the list of terminals gets shorter, which only lasts until the next scan.
fn all_come_back_after_a_crash(app: &mut App, terms: &[String]) {
    let end = std::time::Instant::now() + std::time::Duration::from_secs(4);
    while std::time::Instant::now() < end && saved(app).len() >= terms.len() {}
    unsafe { libc::kill(daemon_pid(app), libc::SIGKILL) };
    app.crash_and_restart();
    for t in terms {
        let (code, v) = app.req("GET", &format!("/v1/terms/{t}"), Value::Null);
        assert_eq!((code, &v["exited"]), (200, &json!(false)), "{t} is lost");
    }
}

fn daemon_pid(app: &App) -> i32 {
    let pid = std::fs::read_to_string(app.fx.state.join("daemon.pid")).unwrap();
    pid.trim().parse().unwrap()
}

#[test]
fn a_task_started_again_after_a_crash_does_not_make_the_next_one_lose_the_other_terminals() {
    let mut app = app("rp-list-crash");
    let mut terms = four_terminals(&app);
    hold(&app, true);
    let (_, held) = task(&app, "held job", true);
    at_the_trust_question(&app, &held);
    terms.push(held);
    wait_for(|| (saved(&app).len() == 5).then_some(()));
    app.crash_and_restart();
    all_come_back_after_a_crash(&mut app, &terms);
}

#[test]
fn a_task_started_right_after_an_upgrade_does_not_make_a_crash_lose_the_other_terminals() {
    let mut app = app("rp-list-upgrade");
    let mut terms = four_terminals(&app);
    let wt = app.fx.wt.to_string_lossy().into_owned();
    let new = json!({"title": "later job", "project": wt, "agent": "codex"});
    let id = app.ok("POST", "/v1/tasks", new)["id"].clone();
    let start = format!("/v1/tasks/{}/start", id.as_str().unwrap());
    let body = json!({"path": common::bin(), "force": true});
    assert_eq!(app.req("POST", "/v1/upgrade", body).0, 202);
    tight(|| common::version(&app.fx.sock).is_some_and(|v| v["epoch"] == 1));
    let t = app.ok("POST", &start, json!({"inPlace": true}));
    terms.push(t["termId"].as_str().unwrap().to_string());
    all_come_back_after_a_crash(&mut app, &terms);
}
